# Agent control and quality checks

Start with the [Milestone A roadmap](roadmap.md) and [workflow](../AGENTS.md).
Check the change at settlement zoom with roofs on. Use the default viewer,
not a new `--*-fixture` flag. The isolated fixtures are being retired.

## Build and run the viewer

Run from the repository root with a Rust 2024 toolchain. The shell examples
use Bash or Zsh, `jq` and `base64`. Keep `bin` set in the same shell for
the examples below. Use the same build throughout a trial.

```sh
set -o pipefail
cargo build --locked
bin=target/debug/strategy-engine
"$bin" --viewer
```

This launches **Live valley** with region streaming and the bread delivery
already running. The top strip shows storage, the time of day, Pause (Space),
Step (N), Map and Home. Choose a tool in the bottom dock, or open
**Overlays**, **View** (F8) or **Scenario**. These panels leave the camera
and scene viewport in place. **F4** reveals the region grid, timings,
delivery ledger and valley inputs. **View → Terrace** parks the valley and
opens the market road.
Drag a building, rotate it with **R** or cancel a drag with **Esc**.
Choose **Live valley** to resume at the same tick, not to catch up elapsed
time. Pan with **WASD**, orbit with **Q/E**, scroll to zoom and press **Home**
to return. For a walk, open `"$bin" --viewer scenes/courtyard.json`,
select **bakery → To mill** and press **P** to play or pause. **N** steps
one tick. See the [controls](../README.md#compare-a-hand-drawn-road).

### Capture the four Live valley views

Use the default window, no startup file and the same display rate for both
builds. [Live views](../tests/traces/live-views.jsonl) pauses the opening
delivery, pulls back to 72 m, returns to settlement scale (56 m), then frames
the mill at 16 m and the bridge at 30 m. Keep the roofs on. The camera follows the street, not the
world origin.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-views.jsonl > target/views.jsonl
for i in 0 1 2 3; do
  jq -sr --argjson i "$i" '[.[] | .png_base64 // empty][$i]' target/views.jsonl |
    base64 -d > "target/view-$i.png"
done
```

### Switch scenes during a delivery

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-valley.jsonl > target/live-valley.jsonl
jq -se '[.[] | select(.png_base64)] |
  length == 7 and .[0].playing and (.[0].regions.pins | length) > 0 and
  .[1].roads.last_refit.door == "south" and .[2].cutaway == "bakery" and
  .[1].traffic == .[3].traffic and .[1].regions == .[3].regions and
  .[1].roads == .[3].roads and
  ((.[4].traffic.tick - .[3].traffic.tick) | . > 0 and . <= 60)' target/live-valley.jsonl
```

The trace switches by button, then by `{"op":"scene","scene":"terrace"}`
and `{"op":"scene","scene":"valley"}`. The reply’s `scene` names the active
view. Wait for **settle** before switching away from a pending valley edit.
Only the built-in scenes have this switch; explicit maps, packages and slots
still open on their own.

### Compare kits side by side

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-scenes.jsonl > target/live-scenes.jsonl
jq -c 'select(.png_base64) | [.scene, .minute, .traffic.tick]' target/live-scenes.jsonl
```

F9 opens the Scenes menu. `buildings`, `barriers` and `crossings` show every
entry of `assets/buildings.json`, `assets/barriers.json` and
`assets/crossings.json` on plain ground, named and in the same light; a new
entry stands there without a code change. The op replies once the comparison
is built. Edits there are refused, and the valley keeps its tick meanwhile.

Picked from the menu, a comparison takes a moment to build. Until it shows, the
reply names it in `opening`, the scene being left is already parked, and only
the Scenes menu and Cancel (Esc) answer; `control` is an error, except
`cancel_wait`, which is what Cancel and Esc send. `settle` waits for it. A
loading save holds the valley the same way. `{"op":"control","control":"drawer","panel":"scenes"}` opens the menu in
every built-in scene, the Terrace included.

### Change the light and lift a roof in either scene

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-controls.jsonl > target/live-controls.jsonl
jq -se '[.[] | select(.png_base64) | [.scene, .minute, .cutaway]] == [
  ["valley",1020,"plot3"], ["terrace",720,null], ["terrace",1320,"bakery"],
  ["valley",1020,"plot3"], ["valley",1020,null], ["valley",720,null]]' target/live-controls.jsonl
```

**F6**, **L**, the roof buttons, selection and **Focus** are one set of view
controls. Both scenes run them through the same handler, and
`{"op":"control","control":"set_time","minute":720}`, `"select"`,
`"cutaway"` (`"id"`, or null to clear) or `"focus"` (`"id"`) reaches it
from `--drive`. Focus centres the shown scene's own camera on the site; the
reply's `camera.target` shows where it went. In the valley, click any site
to select it. Open **Details** on its card for the same fields as the Terrace: kind,
size, door, the stock held there and what its station is making.
Each scene keeps its own clock and lifted roof while the other is shown; the
reply's `minute` is the shown scene's.

**F8** opens the graphics panel: one switch per effect (sun shadows, painted
materials, water surface, bounce light, atmosphere), listed from one table in
`src/render/effects.rs`. An effect that is off skips its work; sun shadows
skip the shadow pass. `{"op":"control","control":"effect","effect":"shadows","on":false}`
does the same from `--drive`, and the reply's `effects_off` lists what is off.
Effects change only the picture, never the world.

### Finish the bread order with the camera away

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-away.jsonl > target/live-away.jsonl
jq -se '[.[] | select(.png_base64)] | length == 5 and
  ([.[1:4][] | .regions.requested[0] < -144] | all) and
  .[2].traffic.status == "shortage" and .[3].traffic.status == "shortage" and
  .[3].traffic.supply.requests[2].delivered == 4 and .[4].regions.requested == .[0].regions.requested' target/live-away.jsonl
```

The trace clicks the overview on the western ridge and never brings the
camera back until the order is done. Regions around the pass are evicted;
the carriers' and the working bakery's regions stay pinned, so grain, flour
and bread keep moving across the seam and the clock never pauses for
streaming. When the bakery runs out of fuel, **Orders → Add 1 fuel** gets
it going again from the same distant view.

The native viewer bakes the bundled `scenes/river.jsonl` with navigation.
Only the immutable package is cached, never session edits. Its directory
is `strategy-engine/river-<key>` under the user cache (`XDG_CACHE_HOME`,
otherwise LocalAppData, macOS Library/Caches or ~/.cache). The key covers
the recipe and build inputs. A damaged or incompatible package triggers
a fresh bake behind the loading panel. Unused older builds are collected
on launch; a running viewer keeps its package until it closes.

Tests and `--drive` use fresh temporary directories. To measure a cold and
warm launch of the driver, set `STRATEGY_DRIVE_CACHE` to an empty absolute
directory for both runs. The driver never defaults to the desktop cache.

### Replay a layout in the viewer

Both `--viewer` and `--drive` take an optional startup file:

- A `.json` map or `.jsonl` engine command sequence opens a **resident**
  world. The viewer applies the edits and trial commands before you take
  control. It doesn't write back to the file. Use **Copy map JSON** for the
  layout, not for saving a running trial.
- A baked `.sqlite` package streams regions and displays saved edits.
  Bake with `--navigation` and at least two connected doors to
  [play a delivery](#play-a-streamed-delivery) at the pass. Without these
  the package opens as a [survey](#stream-a-mountain-pass-and-revisit-a-save).

## Drive the viewer without a window

Use `--drive` for **what a player does and sees**. It sends input through
egui and renders the whole viewer, controls included, without taking desktop
focus. It needs the default build and a wgpu adapter. For **world rules**
use a [session](#run-a-session) instead. These are different input protocols.

Replay the [courtyard walk](../tests/traces/settlement.jsonl) before and
after dragging the fountain out of the way. Use the default window size
and clock for this trace.

```sh
"$bin" --drive --schema
"$bin" --drive scenes/courtyard.json < tests/traces/settlement.jsonl > target/review.jsonl
jq -se 'all(.[]; .editor_error == null) and
  ([.[] | select(.motion.status == "arrived") | .motion.tick] == [649,570])' target/review.jsonl
i=0
jq -r 'select(.png_base64) | .png_base64' target/review.jsonl |
  while IFS= read -r png; do
    i=$((i + 1))
    printf '%s' "$png" | base64 -d > "target/walk-$i.png"
  done
```

Expect `true`. **Open both PNGs**: in `target/walk-1.png` the road bends around
the water; in `target/walk-2.png` it goes straight through the old fountain site.
Can you follow the walker with the roofs on? For your change, exercise the
actual control, assert the main outcome and inspect captures from that build
before opening the PR. A click on a label alone doesn't prove it worked.

Send one action per line. Start with `{"op":"observe"}` to find visible
`labels`, then check `selected`, `editor_error` and the relevant world or
trial fields in the replies. Each input action replies with the frame
after its effect lands, so captions and controls match the world. In the
live valley a refused action also has `refusal`: what the player reads, with
names where `editor_error` has ids.

| Action | Use |
| --- | --- |
| `{"op":"click","label":"To mill"}` | Click the one control with this exact name: a button, toggle, dropdown, row or clickable heading. A control is named by its own text; without one, by the label beside it (a dropdown's or number field's row) and also by the value it shows (a dropdown's current choice). A slider's label names the slider, not its number field. Read-only text never matches, and a disabled control fails. A control clipped by its panel is scrolled into view first; one in a nested scroll area that is itself off view can fail. |
| `{"op":"shift_click","label":"Mathilda · No work · At home"}` | The same with Shift held, as on a name added to a choice. |
| `{"op":"set","label":"Wall","value":4.5}` | Type a value into the one slider or number field with this name. It clamps to the control's current range, so `0` or `100` picks an end. |
| `{"op":"type","text":"return 1"}` | Type into the text field that was clicked last. `{"op":"key","key":"Cmd+A"}` first selects what it holds. |
| `{"op":"key","key":"P"}` | Tap a key. Add e.g. `"hold":30` for a sustained pan or orbit. |
| `{"op":"world_pointer","id":"plot3","action":"click"}` | On a survey, project a loaded site (or the latest vacancy) into the viewport. Optional `at` is an X,Z offset in metres, or an absolute ground point without `id`. Uses the same events as `pointer`, so a covered site can still be missed. |
| `{"op":"control","control":"drawer","panel":"scenario"}` | Open a streamed panel (`clock`, `map`, `scenario`, `overlays` or `view`). Pass null to close it. Check `drawer` in the reply. |
| `{"op":"control","control":"interface","shown":false}` | Hide every strip, panel and marker over the live valley, as **H** does; pass true to bring them back. Check `interface_hidden` in the reply. |
| `{"op":"control","control":"cancel_wait"}` | Stop waiting for a loading save or an opening scene and stay in the shown one, as **Esc** does. An error in the reply's `editor_error` when nothing is waited for. |
| `{"op":"control","control":"home"}` | Return to the starting view and close the open drawer. |
| `{"op":"click_map","at":[-150,-150]}` | Click the survey overview at a world location in metres. If hidden, the driver clicks **Map** before and after the jump. It zooms the map out first when the point is outside its view. |
| `{"op":"wait_for","until":{"state":"at_door","agent":"plot4.1","id":"plot3"},"max_frames":1100}` | Run ordinary display frames until the carrier with this person id reaches a loaded door. Also accepts `carrying` or `returning` (units), `working` (site id), `walking`, `on_deck` or `standing` (agent, sent somewhere and there), `hauling_on` (agent and road), `across_seam` or `together` (two agents), `returning_on` (agents and road), `short` or `fed` (the id of a site that uses up goods), `shortage`, or `complete`. Fails if paused or the deadline (1–3,600 frames) expires. |
| `{"op":"drag","from":[702,370],"to":[655,280]}` | Drag in full-window pixels: the scene, or text that isn't a control. Equal endpoints click. |
| `{"op":"scroll","at":[680,325],"delta":180}` | Zoom over the scene or scroll the inspector. |
| `{"op":"advance","frames":60}` | Run 1–1,200 display frames. Read the trial tick rather than assuming it advanced. |
| `{"op":"settle"}` | On a package, wait for camera motion, prefetch and delivery setup. Playback keeps ticking if playing. |
| `{"op":"capture"}` | Return the current frame with `png_base64` without advancing. |
| `{"op":"listen","seconds":3}` | Run 0.1 to 60 seconds of display frames and return what was heard as `wav_base64`. |

A reply's frame is drawn, and none before it: the frames in between run, take
input and lay out their controls, but nobody would see them. Each frame waits
for the land, route checks, sight and scripts asked for before it, so a trace
plays the same on any machine. To draw every frame set `STRATEGY_DRIVE_DRAW=every`;
F4, `profile_start` and `STRATEGY_GPU_PROBES=1` do so too. To get answers late, as
in a window, send `{"op":"window_pace","on":true}`. A save being loaded, a scene
being opened and a river being solved are waited for by `settle` and `capture` only.

Use `--drive --compact` for large crowds; `{"op":"inspect"}` still returns
one full frame. `replay_state` reads resident traffic or supply at the
current tick. Coordinates above assume 1160 × 740; if you change
`STRATEGY_DRIVE_SIZE`, check labels again and unset it before testing.

### Read frame and renderer counters

**F4** shows the viewer counters. In `--drive` use `profile_start`, exercise
the control, then `profile_stop` and `profile_read` to inspect per-paint CPU
work and uploads. `gpu_status` reports GPU probe availability and, in
`passes`, the mean GPU time of each scene pass over its last 60 runs (the
**GPU** line in F4). Passes are timed only while F4 is open or
`STRATEGY_GPU_PROBES=1` is set; otherwise `passes` is `off`. Every pass is listed; one the newest
frame skipped (its effect is off, or the still sky map was reused) is
`not_run`, `-` in F4; without timestamp queries the adapter reports
`not_measured`. CPU submission time isn't GPU
completion time; estimated renderer bytes aren't measured VRAM.

- **Static mesh:** move a site and check the last upload. A camera move
  shouldn't need to rebuild the whole layout.
- **Zoom:** compare **Last mesh** before and after **Frame sites**. The
  camera and shadow passes can submit different geometry: an offscreen
  roof can still shade the street.

## What we verify now

Report local results in the PR. For example, the targeted ignored test for
the walk above is `drive::dragging_the_fountain_in_the_viewport_shortens_the_walk`
in the `agents` target. Replace `<filter>` below with a relevant test name.

Standard verification for a PR:

```sh
cargo fmt --check
cargo clippy --locked --lib --bins --tests -- -D warnings
cargo test --locked
cargo check --locked --no-default-features
```

The last line only confirms that the headless build still compiles; nothing else exercises it routinely. While iterating, run `cargo test --locked --lib <filter>` so Cargo does not relink integration test binaries on every edit.

`cargo test` builds the engine at `opt-level = 1` with debug assertions and overflow checks on (`[profile.test]` in `Cargo.toml`). A defect that shows only in unoptimised code would be missed; to run unoptimised once, use `CARGO_PROFILE_TEST_OPT_LEVEL=0 cargo test --locked`.

When a PR changes rendering, lighting, or viewer controls, also run the relevant targeted ignored capture test (e.g. `cargo test --locked --test agents -- --ignored --test-threads=4 <filter>`) and inspect the capture. In-process GPU tests share `GpuShared` and run in parallel; only use `--test-threads=1` when debugging a single test. Keep new GPU and trace tests fast: reuse cached valley bakes (`river_valley()`, `Package::with`), compare raw `readback()` pixels rather than PNG-encoding, run tick-waiting `--drive` traces at `speed=4` with low `hz` (`4`–`5`), and never use `std::thread::sleep`. Run `--no-default-features` tests, release geometry sweeps, or full region/readiness stress passes only when changing those specific subsystems.

A test waits for a tick or an event of the engine, never for real time, and steps the simulation as fast as the machine allows. Real time is right only where it is the subject of the test, with a bound that holds on fast and slow machines.

## Run a session

Run `"$bin" --schema` for the [resident commands](../src/lib.rs).
With no flags the binary reads JSON Lines from stdin. Each process owns a
world; each line produces one flushed JSON reply in order. To branch an
experiment, replay the same prefix in two fresh processes. Keep the inputs,
build revision and replies if something fails.

```sh
{
  cat scenes/terrace.jsonl
  echo '{"op":"site","id":"fountain","center":[0,2],"size":[4,4]}'
  echo '{"op":"inspect"}'
} | "$bin" | jq 'select(.result=="snapshot") | .paths'
```

Compare the bakery path before and after the edit. A rejected edit returns
`result:"error"` and leaves the layout in place. The stream can continue
but exits nonzero at EOF if a command failed. Check replies **and** process
status. A failed multi-tick step can advance partway. Read
`{"op":"step","ticks":0}` before continuing.

### Author a map

Send `map` with a whole `plan`, or build it with `road` and `site`. Ground
positions are `[x,z]` metres, east and south positive. A repeated ID replaces
the **whole** object. A site without a door is an obstacle. Compare the
pinned market road above with [auto roads](../scenes/courtyard.json):

```sh
{
  jq -c '{op:"map",plan:.}' scenes/courtyard.json
  echo '{"op":"route","from":"bakery","to":"mill"}'
  echo '{"op":"inspect"}'
} | "$bin"
```

`inspect` shows roads and paths by site. `preview` returns SVG; grey doors
opt out, red doors lack a connection. `pick` identifies visible parts and
the ground at a camera pixel. Session `capture` renders just the 3D view
to `png_base64` and needs a graphics adapter; use `--drive` for the UI.

### Generate an editable village

`generate` replaces the world and returns a plan. Keep the plan to edit a
particular layout, or the recipe to regenerate. `vary` changes one asset
by ID and seed while keeping its parcel.

```sh
"$bin" < scenes/village.jsonl | jq -e '.plan' > target/village.json
"$bin" --viewer target/village.json
```

### Read a working street

Open [street-verge.jsonl](../scenes/street-verge.jsonl) for a small street
with two planted trees. Append the `supply` line from the production scene
to put carriers on it. Press **P** and check the mill, bakery, store and
loads without selection outlines. Keep the camera fixed when comparing
materials or lighting.

```sh
{ cat scenes/street-verge.jsonl; tail -1 scenes/production.jsonl; } > target/street.jsonl
"$bin" --viewer target/street.jsonl
```

## Terrain and streaming

### Inspect a generated pass

Open [highlands](../scenes/highlands.jsonl) and choose **Frame terrain**.
`surface` reads the terrain under a point, ignoring sites; `sweep` moves
a box between two `[x,y,z]` positions and returns first contact. The
[diagonal hill road](../scenes/diagonal-hill-road.jsonl) and
[dry landing](../scenes/dry-landing.jsonl) show a forecast and actual walk.
Neither is a bridge over flowing water.

In the resident viewer on relief without a native road, choose **Draw road**,
click 2–32 terrain points, then **Build road**. Undo a steep turn or cancel
with Esc. The [cart road](../scenes/cart-road.jsonl) uses the same `road`
command with `"level":"native"`. Its 1.2 m ribbon must clear terrain, water
and retaining walls, with at most 10% grade along each terrain facet.
Advance 800 ticks to see a loaded carrier climbing, then 2,739 more to
deliver grain at the forecast tick. The older two-point `native_road`
remains a foot road without the cart grade limit.

### Cross a terrace

In [hillside](../scenes/hillside.json), pin a bakery-to-mill trip with
**T**, then drag the stairs along the wall (`move_stairs`). Check where
the approach reconnects. At an overlap like the [ridge](../scenes/ridge.jsonl),
name the `level`: `ground` or a span ID. Two roads at the same `[x,z]` on
different levels don't meet. Use `route` for a level-tagged `via` itinerary.

### Follow a spillway downstream

Open [river](../scenes/river.jsonl) and follow the spring east. The
[water trace](../tests/traces/river.jsonl) changes the release with
`hydrology`. Look for higher discharge at the seam and a wetter bank.

```sh
cat scenes/river.jsonl tests/traces/river.jsonl | "$bin" |
  jq -c 'select(.result=="water") | [.at,.depth,.current,.wetness,.discharge_lps]'
```

#### Preview the valley without replacing the settlement

On a resident river (including a reopened map), drag or type a land seed,
peak, half-pass, land age, runoff and spillway release. Land age is
hillslope creep in m² (0..16): each relief band is damped as linear soil
creep would damp it, ledges widen, and crests sink below the young peak.
Older land has fewer cliff faces, so its trees and rocks replant too. **Preview valley** solves the
combined draft in the background. A rejected fit names the obstruction or
drainage problem. Pan or zoom the preview, then **Cancel** (Esc) or
**Commit valley**. Preview pauses play; committing a terrain change ends
the trial. **Undo valley** restores the last committed inputs; **Reset
valley** restores the opening inputs. Both check the *current* sites and
roads. **Reset layout** instead discards all edits. Baked surveys don't
offer these controls.

Edits apply in layer order: land, then water, then the authored sites,
roads and walls, then generated cover. Each layer is a function of the
layers above it plus its own inputs, and every edit to land, water or an
authored place replants the cover, so the map always equals its layers
evaluated in order. A land or water edit keeps every authored site, road
and wall, and refuses a change that would put them in the river, a relief
band or behind a wall without access. Cover gives way instead: a building,
wall or rock placed on a generated tree moves the tree. Generated trees and
rocks pass the same placement checks as authored sites, so an exported plan
always reopens. Each cover slot keeps its own random stream, so undo and
reset return the same planting. Editing a tree or rock (by command or in
the exported JSON) makes it authored: the inspector shows it as kept, and
later edits leave it in place. Cancelling a drag restores the map exactly.
The plan's `cover` section lists the slots still generated.

Scene JSONL and headless sessions can apply both inputs in one command,
without requiring an intermediate river to fit:

```json
{"op":"terrain","relief":{"seed":73,"side":384,"peak":12,"half_pass":10},"hydrology":{"runoff_mm_day":25,"spillway":{"id":1,"at":[48,-40],"release_lps":1600}}}
```

An optional `"bench"`, as in a `map` plan, cuts level parcels into that land.

In `--drive`, `{"op":"stage_valley","seed":73,"peak":12,"half_pass":10,"runoff_mm_day":25,"release_lps":1600}`
sets the same draft as the sidebar. Omit a field to keep its draft value.
Click **Preview valley**, then `settle` and check `editor_error`, `valley.phase`
and `valley.cover` (generated slots and how many moved).
The committed `world`, `valley.draft` and original generation `recipe` are
separate. Use `settle` after undo or reset, too.
**Copy map JSON** returns the clipboard text on that action, without the
trial. The [trace](../tests/traces/valley-preview.jsonl) uses the default
window size: cancel the first preview, commit the second, copy it, then
change the release again, undo and reset. Each frame reports
`surface_current_mps`, the mean solved surface speed over the water the
renderer has uploaded. It rises with the 1900 L/s release and falls back
after undo. Water moves on the display clock whenever that value is above
zero, paused or not; the `advance` and `capture` after the reset show the
surface moving while the land stands still. Once a delivery is loaded, every
`capture`, here or from an agent, shows the water, wind, smoke and rain of its
tick instead, so one tick is one picture. It then previews and commits
`{"op":"stage_valley","age":4}` and undoes it. Last, it lays the soil-soak
heatmap on the ground and previews age 4 again: the frame's `heatmap`
(`field`, `unit`, `min`, `max`, and `value` at the camera target `at`)
follows the held preview. `{"op":"control","control":"heatmap","field":…}`
chooses `slope`, `rain` (the plan's mm/day as painted), `soak` (the
drainage graph's per-cell mm/day as painted, resident only), `discharge` or
`depth`, or null for none, in either scene and while an edit is held; the
resident **Heatmap** row and the valley’s **Overlays** use the same control.

The panel's **Paint** section paints a local multiplier on one land input, **Rain**
(the plan's mm/day before soil soaks any) or **Soil soak** (what the soil
soaks of it), at the view's centre: 0–250% on a 24 × 24 grid of 16 m cells
over a 384 m map, where 100% leaves the input as derived and **Erase**
returns the cells under the brush to 100%. Other map sizes refuse paint.
`stage_valley` takes the same stroke as
`"paint":{"input":"rain","at":[x,z],"radius":m,"strength":pct,"erase":false}`,
and `{"op":"paint",…}` with those fields is one hydrology edit in a session.
The plan exports the painted cells as `hydrology.paint` (`[column, row,
percent]` from the northwest corner, cells at 100% omitted); they enter the
plan fingerprint and the package identity, and an unpainted plan keeps the
hash it had before paint existed. While the section is open, both viewers
draw the brush on the ground (the ring where it fades out, the dashed ring
it paints at full strength, and its centre) and the frame reports it as
`brush`. A stroke on an input the plan cannot feel is refused with the
input's own reason: soil soak under direct runoff, which soaks nothing.
Erasing stays allowed. The trace ends by driving panel rows only by their
labels: it opens the **Heatmap** dropdown and picks Slope, types a **Peak**,
opens **Paint**, sets **Radius** and picks Soil soak as the **Brush**.

```sh
"$bin" --drive scenes/river.jsonl < tests/traces/valley-preview.jsonl > target/valley.jsonl
jq -se 'all(.[]; .result == "frame" and .editor_error == null) and
  .[4].valley.phase == "preview" and .[4].world.relief.seed == 73 and
  .[4].valley.cover.moved > 0 and .[24].world.sites == .[0].world.sites and
  .[30].valley.cover.moved > 0 and .[31].world.relief.age == 4 and
  [.[19,21,24].world.hydrology.spillway.release_lps] == [1900,1600,1450] and
  .[19].surface_current_mps > .[21].surface_current_mps and
  .[24].surface_current_mps == .[0].surface_current_mps and
  .[39].heatmap.max > .[35].heatmap.max' target/valley.jsonl
jq -r 'select(.copied_text) | .copied_text' target/valley.jsonl > target/plan.json
"$bin" --viewer target/plan.json  # seed 73, 12 m peak, 25 mm/day runoff, 1600 L/s
```

In the **VALLEY** panel, **Next** previews the next seed without committing it.
The [streamed trace](../tests/traces/streamed-valley.jsonl) goes from the two
banks on seed 73 to the dry pass on 74. After committing 74, **Next** tries
75: the river cannot run downhill, so the viewer explains the refusal and
keeps 74. Discard the draft and undo to return to the original crossing.

In **Live valley**, open **F4** to find the valley inputs. New land is
baked from the package source (the recipe, then a `terrain` line, then its
road lines) off the frame thread, into a private temporary directory. The
package's saved door angles and prop overrides, then each edit the session
made (roads, closures, placed, moved, refitted or vacated buildings, saves),
are taken again on the new package, and the session switches only if every
one still fits; otherwise `valley.error` names the refusal and nothing
changes. New land is not written to the opened package file, so `save` is
refused for the rest of that session, Undo and Reset included. Preview shows the new
land while the committed session and its delivery wait, and refuses other
edits until Commit or Cancel; Cancel resumes the delivery as it was; commit ends the
delivery, as a resident terrain edit ends its trial. `valley.land` is the
committed land and `valley.river_lps` the shown session's peak resident discharge. The
water row chooses **Runoff** (the same mm/day off every square metre) or
**Rainfall** (soil from slope and landscape age soaks part of it);
`stage_valley` takes `runoff_mm_day` or `rainfall_mm_day`. In
`--regions --navigation`, `{"op":"terrain","relief":{...},"hydrology":{...}}`
is the same edit as one command. With the heavy-rain preview held, the
trace clicks the spillway on the overview map, is refused the soak heatmap (streamed regions keep
their solved water, not the drainage graph) and captures slope, discharge
and depth on the previewed land. It then commits the heavy rain, lays the
rain heatmap, paints a 40 m dry patch round the spillway, small enough for
its edge to fall inside the 72 m survey view, and previews it: the heatmap
reads 40–100 mm/day and the previewed river carries less.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/streamed-valley.jsonl > target/streamed-valley.jsonl
jq -se '[.[] | select(.png_base64)] | length == 11 and
  [.[].heatmap.field] == [null,null,null,null,null,null,"slope","discharge","depth","rain","rain"] and
  .[2].valley.land.relief.seed == .[1].valley.draft.relief.seed and
  .[1].valley.notice != null and .[3].valley.notice == null and
  .[3].valley.land == .[0].valley.land and
  .[1].valley.phase == "preview" and .[2].traffic == null and
  .[5].valley.river_lps > .[4].valley.river_lps and
  [.[10].heatmap.min, .[10].heatmap.max] == [40, 100] and
  .[10].valley.river_lps < .[9].valley.river_lps' target/streamed-valley.jsonl
```

#### Where the river goes

The relief bake traces drainage to an outlet and fits a channel to the bed.
A filled hollow can form a level lake. Follow `water` samples to the final
receiver rather than assuming the first pool ends the river. See
[hydrology](hydrology.md) for the solver and outlet rules.

#### Compare the crossing with the spring

On [readiness](../scenes/readiness.jsonl), append these resident queries.
The crossing stays under the calm-reach limit (0.15 m/m); the spring does
not. `first_over_limit` flags a steep pair of wet neighbours. This measures
surface grade, not bridge clearance or walkability.

```jsonl
{"op":"calm_reach","min":[174,32],"max":[186,48]}
{"op":"calm_reach","min":[88,39],"max":[89,40]}
```

#### Carry a cart road over the river

In the resident viewer, **Deck: timber** (one choice per kit in
`assets/crossings.json`) adds `"deck":{"kit":"timber"}` to the same `road`
command. The trace draws a line from the mill street across the calm reach.
Without a deck, the water refuses it. With the deck it is built, and walkers
and carts ride it at deck height.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive scenes/riverside-cart-road.jsonl < tests/traces/crossing-deck.jsonl > target/crossing-deck.jsonl
jq -se '[.[] | select(.png_base64)] | length == 3 and
  (.[0].editor_error | contains("crosses water")) and .[1].editor_error == null and
  .[1].world.roads.cart1.deck.kit == "timber"' target/crossing-deck.jsonl
```

On **Live valley**, choose **Draw road** and what carries it **Over
water**: **Best fit**, **Stone arch** or **Timber bridge**. The pointer
shows the deck and its length, or why the banks refuse it. In JSONL the
same choice is `"deck":{}` or `"deck":{"kit":"timber"}` on `road` and
`preview_road`. A bridge cannot stand in another one: join the standing
bridge's road past either end instead. In the trace flour crosses the
default stone arch, a road traced over that arch is refused, a timber
bridge is drawn beside it over the seam at z = -48, bread comes back over
the timber, and undo waits for its carrier to step off:

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-crossings.jsonl > target/live-crossings.jsonl
jq -se '[.[] | select(.png_base64)] | length == 7 and
  (.[1].roads.road_preview.refusal | contains("in the deck of road bridge")) and
  .[3].roads.road_preview.crossing.kit == "timber" and
  .[4].roads.lines.road1.deck.kit == "timber" and
  (.[5].editor_error | contains("to clear the crossing")) and
  .[6].roads.undone == "road1"' target/live-crossings.jsonl
```

#### Carry a footway down a bank

The `steps` kit in the same file lays a flight wherever the road's ground is
too steep to walk: `"deck":{"kit":"steps"}`. Loaded crews and carts keep off
it while another road goes round. A recipe's `terrace` builds the fall
between two riverside parcels this way, behind a retaining wall from
`assets/terraces.json`. In the default valley the trace stops with the
loaded cart on the ramp, then with the same carrier on the stairs.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-terrace.jsonl > target/live-terrace.jsonl
jq -se '[.[] | select(.png_base64)] | length == 2 and all(.editor_error == null) and
  .[0].traffic.agents[0].position[0] == 142 and .[1].traffic.agents[0].position[0] == 136' target/live-terrace.jsonl
```

### Stream a mountain pass and revisit a save

Bake to a **new path**. Close one process before opening the same package
in another: even the viewer needs exclusive access. This small survey
crosses seams without a multi-kilometre run.

```sh
dir=$(mktemp -d)
"$bin" --bake-regions scenes/range.jsonl "$dir/map.sqlite"
"$bin" --drive "$dir/map.sqlite" < tests/traces/survey.jsonl > target/survey.jsonl
jq -c 'select(.png_base64) | [.camera.target,.regions.requested,.regions.covered]' target/survey.jsonl
```

Open **Map** and click to jump, or replay the [survey](../tests/traces/survey.jsonl).
The old view can remain on screen while the requested regions load. Check
the capture **after** `settle` as well as the transition.

A view is covered when every region it shows, or that can shadow it under
the current light, is loaded. Casters stand sunward of their shadows, so a
low evening sun extends the requirement west, not east. The reach stops at
the second ring of regions (95 m from the target); at the widest zoom under
a very low sun, casters in regions beyond it cast no shadow into the view; the
viewer draws only the required regions so the picture never depends on
where the camera has been.

Use `"$bin" --regions --schema` for the package protocol. In `--regions`,
`focus` requests a neighbourhood and replaces any explicit actor `pins`.
For example, `{"op":"focus","at":[96,-96],"pins":[[-8,-1.75]]}` keeps
the actor's region loaded while the camera moves to a four-region corner.
Use `pump` in a frame loop or `settle` in a trace. `inspect`, `surface` and
`water` read resident regions. `save` persists door angles and prop overrides,
**not** a running trial. The [region trace](../tests/traces/regions.jsonl)
removes a tree, leaves and returns. Run it on the fresh bake above:

```sh
"$bin" --regions --render "$dir/map.sqlite" < tests/traces/regions.jsonl > target/regions.jsonl
head -3 tests/traces/regions.jsonl | "$bin" --regions "$dir/map.sqlite" |
  jq -e 'select(.sites) | (.sites | has("tree140") | not)'
```

### Play a streamed delivery

Bake [river](../scenes/river.jsonl) with navigation. The viewer detects
it automatically. Open **Scenario**. Choose **From** and **To** or keep
the defaults (Store to Watermill). **Deliver 2 grain** checks both routes against the package and
its saved edits, then opens paused. Press **P** to play or pause and **N**
to step. Click the overview to leave the pass; **F4** outlines the carriers'
current and upcoming regions in gold. **Home** brings the camera back
without restarting work. **Scenario → Clear… → End delivery** discards
the delivery and its stock, and its people walk home. The viewer doesn't write gameplay back to the package.

```sh
dir=$(mktemp -d)
"$bin" --bake-regions --navigation scenes/river.jsonl "$dir/river.sqlite"
"$bin" --viewer "$dir/river.sqlite"  # close before running the trace
"$bin" --drive "$dir/river.sqlite" < tests/traces/streamed-delivery.jsonl > target/delivery.jsonl
jq -se 'all(.[]; .editor_error == null) and
  ([.[] | select(.png_base64)] | .[1].regions as $away |
   $away.evicted > 0 and ($away.pins | length) >= 2 and
   ($away.pins - $away.resident) == [] and
   .[-1].traffic.status == "complete" and
   any(.[-1].traffic.supply.stock[]; .site == "plot2" and .good == "grain" and .units == 2))' target/delivery.jsonl
```

Use the default window and clock. In the [trace](../tests/traces/streamed-delivery.jsonl),
the two carriers straddle the seam while the camera is on a ridge.
Check `regions.pins` against `regions.resident`, then watch both carriers
deliver and return empty. This is a dry road, not a river crossing.

Choose **Scenario → Start work** (control `start_work`, action `start_work`).
The supply plan follows from the layout: [roles.json](../assets/roles.json)
says what a building of each role keeps, makes and uses up, with how many
workers and carriers, and every good there is. Whoever makes a good sends it
to the buildings that keep it, or straight to whoever needs it where nobody
does. Several share the work evenly, however far they are, and only what does
not divide goes to the nearest. A building off the road gives
and takes nothing, and its card says so. Press **P**. Grain goes through the
gate, flour across the bridge, bread back and on to the houses, which
[eat it](#let-people-use-up-goods). More houses order bread than the
grain and the fuel there make, so the work ends short.

A building that comes to stand later (placed, built as work, or given a role
or a road) joins the delivery by the same rule, with nothing of what is under
way changed: it is supplied, supplies others, and its places go to whoever is
free, the nearest first, or stay open until somebody is. **Undo** takes it back
out until one of its goods is claimed, a batch begins or somebody has a place
there. The [join trace](../tests/traces/live-joins.jsonl) shows a house, a
workshop, and a second store that is empty when the first gets bread.
A building that only receives can be vacated, disconnected or given another
role during a delivery, once nobody is on the way to it: its orders end, and so
does what it uses up by itself; people keep their needs. What lies there stays,
but goes with a building that is vacated. **Undo** gives all of it back, and a
need of the building goes on with the
wait it had left. A new role in `assets/roles.json` needs no Rust: name
its shape, goods and process, and it is in the build bar and the **Role** menu.
A shape is an entry of `shapes` in `assets/buildings.json`: the size of its
plot, ranges for its walls and roof, its bays and finishes, the props of its
yard and the parts it `carries`, such as a wheel, a loft or a stack. What a part
needs, such as a 4 m wall for a wheel, holds for every shape that names it. A shape
needs at least one role. Without one of its own id, plans and saves name its role.
The kiln in its shed is made that way, as a stand-in; the
[shapes trace](../tests/traces/live-shapes.jsonl) puts one to work, breaks
the back of its roof, which brings its stack down, saves it and loads it again. The workshop is a role alone. The [roles trace](../tests/traces/live-roles.jsonl)
places it and a second mill, which join the work, and shows both staffed and at
work:

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-roles.jsonl > target/roles.jsonl
jq -c '[.traffic.tick, [.traffic.supply.production[]? | [.site, .finished]], .editor_error]' target/roles.jsonl | uniq
```

Open **F4** and press **F7** to see who has each load. At a shortage click
**Orders → Add 1 fuel**.

Run the [bread trace](../tests/traces/streamed-production.jsonl) at 10 display
frames per second. In capture 6 the distant bakery is working without any
active carriers. In capture 7 the two bread carriers straddle the seam.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive "$dir/river.sqlite" < tests/traces/streamed-production.jsonl > target/bread.jsonl
jq -se 'all(.[]; .editor_error == null) and
  ([.[] | select(.png_base64)] |
   all(.[]; (.regions.pins - .regions.resident) == []) and
   .[4].traffic.status == "shortage" and
   .[5].regions.requested[0] < -144 and (.[5].regions.pins | length) == 1 and
   (.[6].regions.pins | length) >= 2 and
   .[-1].traffic.status == "shortage" and .[-1].regions.pins == [] and
   .[-1].traffic.supply.requests[2].delivered == 4)' target/bread.jsonl
```

### Preview a building edit

Pick **House** and try the grass beyond either end of the starting street.
No vacancy is needed. The fitted shell follows the pointer while a worker
checks access. Only applying the edit holds the delivery.
Mint means the edit fits. The outer line marks the setback; gold ground
marks a canopy or wheel. The arrow shows the path to the door; the dark strip
is the loaded approach. A red ghost explains the refusal beside the building.
The checks stop at the first blocker, so a refusal may not include a path.

Click to build or release to move. A click during a check holds that exact
position until the result arrives. A refusal leaves the map unchanged.
**R** turns the door; Shift-click keeps the build tool. **Esc** or right-click
cancels the tool, then clears the selection. **P** pauses play.

The [default valley trace](../tests/traces/live-placement.jsonl) uses
`world_pointer` for `click`, `hover`, `press`, `release` and `right_click`.
`shift_click` keeps the tool and `double_click` finishes a road. `pointer` takes the same actions with `at` in
full-window pixels instead of metres. Use `settle` before inspecting
`roads.preview`; `roads.checking` distinguishes a fitted ghost from a checked one.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-placement.jsonl > target/live-placement.jsonl
jq -se '[.[] | select(.png_base64)] |
  any(.[]; .roads.preview.refusal != null) and
  any(.[]; .roads.last_place != null) and
  any(.[]; .roads.last_move != null) and
  any(.[]; .roads.last_refit != null) and
  .[-1].roads.vacancy != null and .[-1].roads.tool == null' target/live-placement.jsonl
```

In `--regions --navigation`, wrap any `place_site`, `move_site` or
`refit_site` command as the `edit`:

```json
{"op":"preview_site","edit":{"op":"refit_site","id":"plot3","door":"south","role":"store"}}
```

The reply includes the plan, reserved bounds, door path, loaded motion and
any refusal. On a slope, `foundation` gives the level, base, tread count and
drop per step. The worker can snap a crowded aim to a nearby clear shoulder:
compare `edit.center` (where you aimed) with `plan.center` (where it fits).
Send the inner command to commit, or discard the reply to cancel.

### Undo a layout change

Use the toast's **Undo** for six seconds after an edit, or **View → Undo layout**,
**Cmd+Z** on macOS or **Ctrl+Z** even after it fades. The last 16 accepted site, road and gate changes are
reversible in order, back to the last change that was not yours: a part that a
blow broke, a gate or road that a script turned, or work that it ordered and
builders finished. Undo then says what ended it. Work that you ordered is yours.
Undo restores the layout, not a save of the delivery:
the clock, stock and loads stay current. If a door is busy or a carrier
would be stranded, finish the delivery and retry. A building still assigned
to the order cannot be removed until you clear it.

[Try it during a delivery](../tests/traces/live-undo.jsonl). The trace
clicks a blocked site, Shift-builds a house and clicks Undo. It then
tries two bad road points, removes a good one, double-clicks to finish
and uses Ctrl+Z.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-undo.jsonl > target/live-undo.jsonl
jq -se '[.[] | select(.png_base64)] |
  any(.[]; .roads.undone == "site1") and
  any(.[]; .roads.road_preview.refusal != null) and
  .[-1].roads.undone == "road1" and .[-1].roads.lines.road1 == null and
  .[-1].traffic.tick > .[0].traffic.tick' target/live-undo.jsonl
```

With `--regions --navigation`, send `{"op":"undo_layout"}`. A package
save is a boundary: you cannot undo earlier layout changes across it.

### Place or vacate during play

On a navigation-baked settlement, choose a house, store, mill,
watermill or bakery. Click the centre of a free, dry 5 m plot. The door
faces the nearest road. The centre determines the owning region; the
building may span a seam. The session supports up to 16 buildings.

Off the graded street the stone base accepts up to 1 m of relief under
the building. Steps lead to a dry path within 16 m of the centre. It
follows the ground at up to 25% grade, with room for a loaded carrier.
The terrain, river and baked roads do not change. A later road can shorten
a graded connector but does not move a fitted flight of steps.

The [natural ground trace](../tests/traces/live-foundations.jsonl) checks
water and steep land, builds two houses, leaves the valley centre and
returns. Watch the carriers climb the steps to deliver grain.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-foundations.jsonl > target/foundations.jsonl
jq -se '.[-1].traffic.status == "complete" and
  any(.[-1].traffic.supply.requests[]; .from == "site1" and .to == "site2" and .delivered == 2)' target/foundations.jsonl
```

Select a building. **Vacate** (**Delete** or **Backspace**) removes it and its approach. The last
building and sites still referenced by the trial (including stock and pending
orders) cannot be vacated.
After clearing a finished delivery, select the new site in a destination dropdown.

The equivalent `--regions --navigation` operations are `vacate_site` with
`id`, and `place_site` with a fresh `id`, `role` and `center`. Both `place_site`
and `move_site` accept an optional `door` side and a `turn` in degrees, which
turns the whole building clockwise about its centre. With neither, a new
building faces the nearest road squarely, at whatever angle the road runs, and
a moved one keeps the way it stood. The vacancy reply includes the centre. Neither command changes the source package.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive "$dir/river.sqlite" < tests/traces/streamed-plots.jsonl > target/plots.jsonl
```

### Refit a standing building

Click a building, then **Refit** and a door side, **Size** or **Shell**. Stage
one or more changes, even if an intermediate choice is blocked. Click on
the map or press **Enter** to apply when the layout fits. **R** on a selected
building previews the next door side directly; **Shift+R** turns the whole
building to the next 15°, the angle field to any degree and **Road** its door
to the nearest road. `turn_site` does the same from `--drive`, with a `turn` or
without one to face the road:

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-turned.jsonl > target/live-turned.jsonl
jq -se '[.[] | select(.png_base64)] | .[1].roads.last_refit.turn == -61.4 and
  .[2].roads.preview.plan.turn == 118.6 and .[3].roads.preview.edit.turn == 0 and
  ([.[4].traffic.supply.requests[] | select(.to == "plot3").delivered] == [2])' target/live-turned.jsonl
```

The centre and site ID stay fixed. Width and depth are X and Z in metres
(4–6 each) before the turn; changing the door side does not swap them. Placing or
refitting a store reserves the 1.5 m loading canopy on the door side.

The shell is architectural. Stock, crew homes, requests and production
stay with the site ID. A store shell does not turn a bread order into a
storage job. In `--regions --navigation`, supply any one or more fields
in a single edit; all must fit together:

```json
{"op":"refit_site","id":"plot3","door":"north","size":[4,4],"role":"store"}
```

The reply gives the fitted door, size and shell and reports
`production_changed: false`. Replay the bread delivery during the refit:

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive "$dir/river.sqlite" < tests/traces/streamed-refit.jsonl > target/refit.jsonl
```

### Move a building during a streamed delivery

Drag an idle building, or select it and choose **Move** (**M**), then click
the new centre on dry, gentle ground. A busy door, running
batch, collision, blocked approach or broken route refuses the edit without
ending the trial. Moves last for this session, including after camera eviction.

The [move trace](../tests/traces/streamed-move.jsonl) chooses **Start work**,
tries to move the occupied mill, then moves the idle bakery two metres.
After leaving and returning to the pass, capture 5 shows flour arriving at
the new door. Use the same command headlessly:

```sh
echo '{"op":"move_site","id":"plot3","center":[134,-77]}' |
  "$bin" --regions --navigation "$dir/river.sqlite"
STRATEGY_DRIVE_HZ=10 "$bin" --drive "$dir/river.sqlite" < tests/traces/streamed-move.jsonl > target/move.jsonl
```

### Close the bridge during a streamed delivery

In the default valley the road descends from the store through the gate
to the mill bank. The two parcels follow the land independently. The
connecting road drops 0.76 m over 8 m, within the 10% cart limit. To
inspect the descent, send this trip to the baked package:

```sh
echo '{"op":"forecast","route":{"between":{"from":"plot1","to":"plot2"}},"speed":2,"width":0.8,"height":1.8}' |
  "$bin" --regions --navigation "$dir/river.sqlite"
```

The default [recipe](../scenes/river.jsonl) sends plot 3 to the far bank
with `"crossing":{"plot":3}`. This requires a riverside street, a dry
landing and a calm crossing within the kit's span, seat and grade
limits. It takes the highest ranked kit in `assets/crossings.json` that
fits the river and its banks: a stone arch, else a timber deck.
`"kit":"timber"` asks for one by name.
Road and deck may both cross region seams. If no crossing fits, the town
stays on one bank, or on the dry pass if no bank fits. On Live valley a new land
seed refits the town and the panel reports a missing bridge. Other
terrain edits keep the town in place and cannot drain a built bridge.

On **Live valley**, click the bridge and choose **Close road · carriers detour** while flour is on
the deck. Whoever is on it walks over, and the next loads go round the
river, a long way. Reopen it and watch the bread come back.
Then **Scenario → Clear… → End delivery**, **Deliver 2 grain**; the clock keeps
running. This trip stays on the mill bank, so you can close and reopen the
bridge during the delivery.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/streamed-bridge.jsonl > target/bridge.jsonl
jq -se 'all(.[]; .error == null and .editor_error == null) and
  ([.[] | select(.png_base64)] |
   .[1].roads.last_edit.closed and
   (.[1].roads.last_edit.past_fork | length) > 0 and
   .[3].playing and .[3].roads.last_edit.closed and
   .[4].playing and (.[4].roads.last_edit.closed | not) and
   .[-1].traffic.status == "complete" and
   any(.[-1].traffic.supply.stock[]; .site == "plot2" and .good == "grain" and .units == 2))' target/bridge.jsonl
```

### Follow a carrier during a streamed delivery

Click a carrier or the cart they pull. The card says what they do and carry,
between which buildings and for which order. **Follow** keeps the view on them
until you move it; zooming keeps following. The button beside **Step** plays
at 1, 2 or 4 times the pace. The tick stays the same, so every speed ends at
the same tick with the same stock.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-carrier.jsonl > target/live-carrier.jsonl
jq -c '[.traffic.tick, .speed, .carrier.name, .carrier.following, .carrier.resident.carrying]' target/live-carrier.jsonl | uniq
```

As controls: `{"op":"control","control":"speed","rate":4}`, with 0 to pause,
`select_carrier` with a person's `id`, and `follow` with `carrier`, or null to
let go. The reply's `carrier` holds the picked carrier's own state.

**Take off the job** works at any point of a trip. A load not yet picked up is
free for another carrier. One in hand goes back to where it came from: the
carrier walks on to a spot with room beside the road, lets the others by and
walks home. After the hand-off they only walk home. They take no load until
**Back to work**, and an order that nobody at work can carry says that it
waits. As a control: `{"op":"control","control":"duty","carrier":"plot12.1","on":false}`.

**Give work…** on a person's card, and **Give to…** or **Replace …** on the card
of a building that is short of a hand, give somebody a job there. They finish
the trip they are on by the rules above and walk to the new work; what they
left is free. The place has to be free too, or of somebody off the job, whom
`instead_of` names:

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-another-job.jsonl > target/another-job.jsonl
jq -c '[.traffic.tick, .refusal, (.left_work[]? | [.resident, .site, .makes])]' target/another-job.jsonl | uniq
```

As a control: `{"op":"control","control":"employ","carrier":"plot12.1","site":"plot2","makes":"flour","instead_of":"plot5.1"}`,
with `makes` null for a carrier. A `--regions` session takes `employ` with
`resident`.

**Send**, then a click on a building, a road or open ground, sends a carrier
who is off the job there. Moving the pointer draws the way they would take and
its length, or a cross and what bars that spot: water, a steep slope, or
something in the way. The way is looked up again as they walk on. A spot that
is taken moves to the nearest free one. A refused click changes nothing and
keeps the tool. They bring back what they hold first, step aside for whoever
comes the other way, and wait at the place. **Send** again takes them elsewhere
from wherever they are, and **Back to work** walks them home to their crew.

An edit under way looks for a new way at once: a wall or a closed gate sends
them round, a breach or a new gate lets them through. With no way left they
stop where they are, and go on once another edit opens one. Only an edit that
would take the ground they stand on is refused.

Crews and laden carriers keep to the roads as long as those lead there without
a long detour: the kit's `gaits` price a metre of open ground at six of road
for them, and tell how steep and how narrow a way may be. Shut the watch gate
with a load on its way: the crew leaves the street in front of the wall, goes
round its end in file and is back on the road behind it. Its card says why, and
the line shows where. Two crews never meet off the road: one waits at its door,
and its pin says for whom. An edit that leaves a crew no way at all is refused
and says who needs it. What nobody can refuse, a part that is struck down or
work that comes to stand, sends them round, or stops them until a way opens.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-crews-off-road.jsonl > target/crews.jsonl
jq -c 'select(.png_base64) | [.traffic.tick, .roads.last_edit.rerouted, .editor_error]' target/crews.jsonl
```

As a control, with a building's ID or a point [x,z] of a road or of open ground:
`{"op":"control","control":"send","carrier":"plot12.1","to":{"site":"plot2"}}`,
`"to":{"road":[136,-5]}` or `"to":{"ground":[110,30]}`. `aim_send` takes the
same fields and only previews: once settled, `roads.send_preview` in the reply
holds the `points` of the way or the `refusal`. The agent's `walk` in the reply
holds its `phase` (`pending`, `waits`, `walks` or `stands`), whom they let by
(`waits_for`), where they go, their position, and `barred` when they stopped
for want of a way. A trace waits for them with
`{"op":"wait_for","until":{"state":"standing","agent":"plot12.1"},"max_frames":1500}`.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-open-ground.jsonl > target/open-ground.jsonl
jq -c '.roads.send_preview.way | select(.) | {to, refusal}' target/open-ground.jsonl
```

### Put somebody of another kind on the ground

A kind of actor is an entry of `kinds` in `assets/villagers.json`: a body, its
colours, a gait (the steepest slope and the price of open ground) and what it
`can` do. `carry` is asked before someone joins a crew, `work` before they make
something at a building, `home` before they get a house and `see` before anyone
asks what they see. Who can `tell` reports what they saw, and it is those who
cannot that they report. `strike` says how far someone reaches, how hard a blow
is and how many ticks lie between two; `null` is a kind that cannot. `takes` is
the harm a body of the kind can take. `heals` says how much `harm` goes every so
many `ticks`, and `when`: `always`, or `off_the_job`, while they have no work,
load or order to strike. `null` is a kind that does not heal, and whoever has
fallen never does. The first entry is the villager.

Under **Scenario**, **Put on the ground** and a click put one there. Before the
click a ring shows where they would stand, or a cross and why not; Escape or
closing the panel puts the tool down. People stand 2.5 m apart, so that another
one can always pass between them. They are picked, followed and sent like a
carrier off the job, with or without a delivery, and stay out when one ends or
another starts. **Remove** on their card takes them away. An order to do what
their kind cannot is refused, and changes nothing. Undo covers the layout, not
them.

```json
{"op":"control","control":"put_person","kind":"stranger","at":[110,30]}
{"op":"control","control":"send","carrier":"stranger#1","to":{"ground":[112,14]}}
{"op":"control","control":"remove_person","carrier":"stranger#1"}
```

`aim_put` takes the fields of `put_person` and only previews: once settled,
`roads.put_preview.landing` holds the `spot` or the `refusal`.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-actor-kinds.jsonl > target/actor-kinds.jsonl
jq -c '.traffic.agents[]? | select(.kind) | [.person, .walk.phase, .walk.position]' target/actor-kinds.jsonl | uniq
```

### Strike a person or a part

**Strike** on the card of someone whose kind can, then a click on a person, a
wall, a building or what stands by it. They walk to where they reach it and
strike until it comes down or they fall, or until **Stop**, **Send** or **Back
to work**. As many as fit in reach take a place; the others wait close by and
move up. Whoever only stands in such a place is sent aside. Whoever strikes
somebody who goes indoors waits until they come out. A part takes what the kit
says of the rubble it falls as (`takes`). One that can take no more breaks as by
`break`, but Undo does not put it up again: that takes a repair. Undo takes no
blow back, from a part or from a person. Whoever takes no more falls: they lie there with their
load, keep their name, house and work, and take no orders, in this delivery and
after it.

```json
{"op":"control","control":"strike","carrier":"stranger#1","target":{"part":{"site":"watch2-b3","part":"stakes"}}}
{"op":"control","control":"strike","carrier":"stranger#1","target":{"person":"plot12.1"}}
{"op":"control","control":"strike","carrier":"stranger#1","target":{"kinds":["villager"]}}
{"op":"control","control":"strike","carrier":"stranger#1","target":null}
```

With `kinds` for a target they strike at sight: whoever of these kinds they see
for themselves, the nearest first. They finish the walk they are on until they
see one, follow while each look has them, and take the next one when that one
fell or is out of sight. With nobody in sight they stand and look on, until
they are told otherwise. Whoever loses sight of whom they walk after goes on to
where they last saw them, and stands there if they see nobody by then, also if
that one fell or is gone: they do not know. If they see them fall they stop at
the first place with room. The
same order again changes nothing. They look once a second and act on it a second
later. Whom they see is told to nobody. In the reply `strike.prey.who` is whom
they go for and `strike.prey.last` where they saw them last.

In the reply an agent's `strike` holds the order, with `waits` (`room` or `way`)
for whoever has no place in reach, `ready` the tick before which no blow of
theirs lands, whatever they are told, and `fallen` where they lie. `valley.harm`
lists every hit part that stands, what is left of it, who struck it last and
why it has not come down. The census has everyone's `condition`, and whoever is
hurt wears a bandage. The engine's `custody_trace` adds the latest `blows`. A trace waits with
`{"state":"harmed","id":…}`, `{"state":"broken","id":…,"part":…}` and
`{"state":"fallen","agent":…}`. Looking for a way to whom somebody follows holds
the clock, never the picture, once `window_pace` is on as in a window.

`take_load` has somebody who is off the job, and can carry, take up the load of
whoever fell. It keeps the name of whom it fell from first, in every delivery.
As they take it up it is settled where it goes: to its order while that wants
one more, else back to where it came from. They follow no other order until it
is there, and no delivery ends or starts before. With no way on and none back
they set it down where they stand, for anybody to take. `traffic.supply.lost` in
the reply has every load that fell, and `now`: it `lies`, `awaits` or is
`carried` by its `taker`, or was `brought`.

```json
{"op":"control","control":"take_load","carrier":"villager#1","load":"plot12.2"}
```

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-harm.jsonl > target/harm.jsonl
jq -c 'select(.png_base64) | [.traffic.tick, .valley.harm, [.traffic.agents[]? | select(.fallen) | .person]]' target/harm.jsonl
```

### Give several people one order in the streamed valley

Drag a box over the ground to choose everyone out in it, and the crews indoors
under it. Shift-click adds or drops one, and Shift-drag adds a box. Shift-click
a building, or its pin, to add everyone its pin counts inside, or to drop them
if all are in already. A box or a building with nobody to take says so; a
Shift-click on anything else keeps the choice. A building's card opened over a
choice keeps it, so Shift-clicked names there add to it, and **Esc** goes back
to them. Their card has
**Send**, **Hold** and **Stand down**, and lists the work each left and what
waits for it. Before the click, every way is drawn with the spot at its end.
A hollow mark over someone means on the way, a filled one that they hold, and a
red one that no way leads on. If one of them cannot follow an order, nobody
does, and the list gives each who cannot the reason. Standing down puts everyone back to
their work, or to where they stood; Undo covers the layout, not this. Whoever is
ordered alone leaves the group. So does a crew when its delivery ends or another
starts, and a notice names them. Whoever falls stays on the list as fallen and
follows no order: Shift-click them out of the choice and the others do. An order
to a group ends what any of them strikes, and nobody who strikes asks one of a
group to make room.

```json
{"op":"control","control":"choose_people","people":["plot12.1","plot5.1"]}
{"op":"control","control":"choose_inside","site":"plot6"}
{"op":"control","control":"aim_group","people":["plot12.1","plot5.1"],"order":{"go":{"ground":[128,-36]}}}
{"op":"control","control":"group","people":["plot12.1","plot5.1"],"order":"hold"}
{"op":"control","control":"group","people":["plot12.1","plot5.1"],"order":"stand_down"}
{"op":"control","control":"read_parted"}
```

Once settled, `roads.group_preview.look` holds the `ways` or everyone who is
`refused`. Every reply has the `chosen`, the `groups`, who was `refused` last,
and `parted_unread` until the notice of who left is read. In a
`--regions --navigation` session, send `group`, `preview_group` and `groups`.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-group.jsonl > target/group.jsonl
jq -c '.groups[]? | [.group, (.people[] | [.resident, .doing, .site, .waits])]' target/group.jsonl | uniq
```

### Find who lives and works in the streamed valley

Everyone has an id for good, such as `plot4.2`: the second person registered
under plot4. It never says where they live or work now. Commands, saves and
traces use the id; the player reads a name, and replies hold both. A person
gets their name when they are registered, from the list in `assets/names.json`:
the valley's seed and their id say where in it to look for one that nobody has.
When every name is given, the list goes round again as "Alda 2". A save keeps
everyone's name, so another list changes nobody in it. A house holds as many
people as `household` in `assets/roles.json` allows, by one roll on the
valley's seed. A delivery fills its crews with the free people who live
nearest by road; hands who find no house are registered under their workplace.
Click a building for who lives and works there, and a carrier for their home
and workplace. Whoever has no work is listed at home and not walked.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-people.jsonl > target/people.jsonl
jq -c 'select(.people) | .people[] | select(.work)' target/people.jsonl
```

`inspect` holds the census in `people`, and every reply the selected building's
in `household`. In a `--regions --navigation` session, ask `census`, or
`{"op":"resident","id":"plot12.1"}` for one person; `duty` and `send` take the
same id.

### See what a person or a tower sees

Pick a carrier or a tower of a wall and press **Show what they see**, or use
their row under **Overlays**. The ground they see stays as it is, inside a
yellow line. Hidden ground lies in deep shade, ground that is only too dark is
blue, and everything too far away has a thinner shade past a grey line. What
hides the most has an orange outline. The view follows a walker, a break and its undo, the hour, mist, rain
and lamps. The camera and lifted roofs change nothing.

As a control: `{"op":"control","control":"sight","viewer":{"person":"plot12.1"}}`,
or `{"tower":"watch"}`, or null to take it off. The reply's `sight` holds the
square metres seen, hidden and too dark, who is in reach and whether they are
seen, and what hides most. `took_ms` is the time to read the ground and to look.
To ask without the overlay, send
`{"op":"sight","viewer":{"tower":"watch"},"at":[128,-31]}`: `sees` in the reply
says how a person standing there looks, and the part that hides them. Give
`height` for a point instead of a person, or leave out `at` for the whole view.
A point off the map is refused; regions the camera has not drawn are read first.

The trace asks from the street and past the gate, at night, in rain, with the
store's roof lifted, from the tower, and through a broken palisade panel until
undo and a load. Then it shows the whole valley and takes the viewing tower down.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-sight.jsonl > target/sight.jsonl
jq -c 'select(.editor_error)' target/sight.jsonl
jq -c 'select(.sees) | .sees.point' target/sight.jsonl
jq -c 'select(.png_base64) | .sight | select(.) | [.name, .seen_m2, .hidden_m2, .dark_m2]' target/sight.jsonl
```

### Hear from a scout who was seen where

Whoever is off the job looks around as they go and remembers whom they saw of
a kind that does not `tell`, where, and when. Their card says **Not told yet**.
The valley knows nothing of it until they come to a house or the store. Then a
pin stands where the others were last seen, with how long ago that was; it
does not follow them. Once somebody tells that the place was seen empty, the
pin says so. If the delivery ends while someone is on the way home, nobody
hears what they saw, and a notice says that.

**Map** lists each sighting with the hour it was seen and the hour it was told.
Ground nobody has told of is dark there, and ground told of gets darker with
age. It never says that ground is safe. **Reported ground** under **Overlays**
shows the same in the scene.

As a control: `{"op":"control","control":"reports","shown":true}`. To ask, send
`{"op":"sightings","at":[112,0]}`. `sightings` in the reply holds for each
person seen the place, who saw them, the `seen` and `reported` moments (`tick`,
and `minute` of the clock) and `age_minutes`; `at` is `unseen`, `clear` or
`taken`. With `"person":"plot12.2"` it is what that person has yet to tell. A
trace waits for a report with
`{"op":"wait_for","until":{"state":"reported","person":"stranger#1"},"max_frames":1500}`.
How often people look, how far and who does is in `assets/sightings.json`, and
`reports` in `assets/roles.json` says which buildings take reports.

The trace sends a scout past the palisade to three strangers, saves, and walks
the scout home. Then it loads, closes the gate behind the scout and waits for
the same report again.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-sightings.jsonl > target/sightings.jsonl
jq -c 'select(.sightings) | .sightings | [.now.tick, .at, (.sightings[] | [.who, .seen.tick, .reported.tick, .age_minutes])]' target/sightings.jsonl
```

### Take the miller off work in the streamed valley

Open the default viewer. A role states the `workers` of what it makes: one at
the mill and one at the bakery. They set out from
home when the delivery starts, and are drawn beside the door while they work
inside. Select the mill, choose its worker under **Works here** and **Take off
the job**. The batch stops where it is, the mill's card and pin say whom it
waits for, and no more flour comes. **Back to work** brings the same person
back, and the batch goes on from there. A process with no `workers` runs by
itself.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-staffed.jsonl > target/staffed.jsonl
jq -c '[.traffic.tick, .household.waits_for, .editor_error]' target/staffed.jsonl | uniq
```

### Draw a wall and fit a gate in the streamed valley

Open **Live valley** without a file. The street's houses leave no room for a
wall, so vacate one facing pair first. Choose **Wall** and click an end, the
tower and the other end. The points keep to whole metres and right angles. The
ghost turns red and hatched where a click would be refused, with the reason
at the cursor. With **Gates at roads** on, a road that crosses squarely gets
a gate. **Backspace** takes back a point, **Esc** or a right-click gives up
the line, and **Ctrl+Z** undoes a finished one. **Gate** fits a gate into a
standing wall; rings mark where a road that stops short points at it. Click a
piece for **Remove piece**, **Remove wall**, **Break** and, on a gate,
**Close gate**.

Walls stand on slopes as far as their kit allows. `seating` in
`assets/barriers.json` says how: `steps` keeps each piece level and carries
its footing down to the ground, up to `fall` metres; `follows` rakes the
panels up to `slope`, bending at the middle, and leaves the ground by at most
`bow`. A gate takes `rise` metres of fall in its road. Any ground road up to
2 m wide that runs straight and square through the opening can pass it,
fitted or drawn.
Decks, stairs and retaining walls stay clear of every piece.

**Break** on a building or a wall piece lists the parts that still stand and
what each would bring down; hovering one tints it and those. `parts` in the kit
(`assets/barriers.json`, `assets/buildings.json`)
gives a part its `name` (and which `end` it is at), what it rests `on`, how many
of those it `needs`, and the `rubble` it `falls` as. The volume that fell heaps
up against what still stands, whose torn ends reach in by `ragged`; `way` is the
width it leaves open, with nothing on the track down its middle. A breached
panel lets a road through, a fallen tower does not, and a gate that lost a leaf
stands open. A break that would leave a delivery no way, or fall on a carrier,
is refused. A house wall takes its side of the roof with it and opens the room
to rain, sun and anyone; its rubble stays off the way to the door, and it is
not moved or refitted until the break is undone. Lifting the roof only hides it.

What is set out beside a building or a street breaks the same way: click a
stall, barrel, sign, well or lamp post. `assets/props.json` gives each prop its `parts`,
the rubble they fall as (`nothing` for water), and the `yard` of a building's shape lists them; a
part that rests on `wall` hangs from the wall it is set out at and falls with
it. The shapes and lights are in `assets/parts.json`, each `of` one part. A prop
takes one shape at its `size`, more of them `with` it, or both: a stack is
three of the same barrel, so it adds no draw. Its id is its building's and its
own, as `plot1/stall`. Where it stands is worked out from
the roads and buildings around it, so only its damage is saved. Its rubble stays
clear of roads, doorsteps and whatever stands beside it. An edit that would set
a prop on ground a carrier still needs from the old layout is refused, by the
carrier's name; what stood there before refuses nothing.

The drive controls `lay_wall`, `fit_gate`, `remove_wall`, `gate` and `break`
(`id`, `part`) make the same edits. In `--regions --navigation`,
`preview_wall` takes an `edit`: a `wall` with one to three points, a
`fit_opening` or a `break`. It replies with the refusal, the nearby door
paths, the roads the line would cut and the parts that would drop, and never
changes the map.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-wall-tools.jsonl > target/wall-tools.jsonl
```

The slope trace lays a stone wall down a hillside, is refused on a steeper
one, and gates the cart ramp and the bridge road. With the bridge gate closed
the next loads go round the river. The ramp gate closes on two carriers
under way: they take the stairs, it reopens, and the grain arrives.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-slope-walls.jsonl > target/slope-walls.jsonl
jq -se 'all(.[]; .editor_error == null) and ([.[] | select(.png_base64)] | length == 7 and
  (.[2].roads.wall_preview.refusal | contains("too steep")) and
  .[4].roads.gates["wall2-gate1"] and .[4].roads.last_edit.rerouted[0].ids == [0,1] and
  (.[6].roads.gates["wall2-gate1"] | not) and
  .[6].traffic.supply.requests[0].delivered == 2)' target/slope-walls.jsonl
```

The breach trace breaks a panel, lays a road through the gap and closes the
gate: two carriers under way take the breach. Breaking a leaf then forces the
gate open, and one undo hangs it shut again.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-breach.jsonl > target/breach.jsonl
jq -se 'all(.[]; .editor_error == null) and ([.[] | select(.png_base64)] | length == 7 and
  .[2].roads.last_break.dropped == ["walk","crenels"] and
  .[3].roads.last_edit.rerouted[0].ids == [0,1] and
  .[4].roads.gates["wall1-gate1"] and (.[5].roads.gates["wall1-gate1"] | not) and
  .[6].roads.gates["wall1-gate1"])' target/breach.jsonl
```

The build trace breaks a panel of the palisade and orders its repair as work.
Timber comes from the Store and somebody walks there; taken off half way, the
work waits for them, also after a load. Once the panel stands, a Send through
the gap goes round again. Of two more repairs the second lacks timber.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-build.jsonl > target/build.jsonl
jq -se 'all(.[]; .editor_error == null) and ([.[] | select(.png_base64)] | length == 8)' target/build.jsonl
```

The goods trace aims a palisade in the meadow as work: the pile and the way of
its timber show before the click. The timber comes over the grass, also after a
load, and the wall stands. A breach is supplied round the shut watch gate, and
work in a bend of the river behind another shut gate is refused by its name.
Then a raid breaks the panel again and meets the group that holds the gate.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-goods-to-work.jsonl > target/goods.jsonl
jq -c 'select(.png_base64) | [.traffic.tick, .editor_error, (.traffic.supply.works[]? | [.id, .phase, .drop.side])]' target/goods.jsonl
```

What a part costs is `costs` of the material it falls as, in the kit's own
file: the goods by their id in `assets/roles.json`, and the ticks of work. Every
material has to say it, with no goods if it takes only the work. The materials
trace orders a palisade and a stone wall side by side: each sign names every
good it still lacks, also while its builder is off the job. Both are called off
before anything left the Store, and a
piece of the curtain and one of the palisade are repaired beside each other. The
fourth still waits for stone on a carrier's back to be out on the road.

```sh
STRATEGY_DRIVE_HZ=8 "$bin" --drive < tests/traces/live-materials.jsonl > target/materials.jsonl
jq -se 'all(.[]; (.editor_error // .error) == null) and ([.[] | select(.png_base64)] | length == 5)' target/materials.jsonl
```

The ruin trace lifts the roof of a house, then breaks its back wall from the
card and the front wall of the mill during a delivery. Lifting a roof breaks
nothing; a broken house cannot be moved. Carriers go on through the mill's
door, and two undos mend both.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-ruin.jsonl > target/ruin.jsonl
jq -se '[.[] | select(.png_base64)] | length == 6 and
  .[1].cutaway == "plot5" and .[1].roads.last_break == null and
  (.[2].editor_error | contains("plot5 is broken")) and
  (.[3].roads.last_break.dropped | contains(["roof_front","loft"])) and
  .[4].traffic.tick > .[3].traffic.tick and
  .[5].roads.last_break == null' target/ruin.jsonl
```

The props trace breaks a post of the store's stall, then the wall its sign
hangs on; the barrels beside it stay, and an undo restores each. A stall and
a stack of barrels left broken do not stop the delivery that passes them.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/live-props.jsonl > target/props.jsonl
jq -se 'all(.[]; .editor_error == null) and ([.[] | select(.png_base64)] | length == 5 and
  .[1].roads.last_break.dropped == ["canopy"] and
  .[2].roads.last_break.dropped == ["roof_right","store_sign/bracket","store_sign/board"] and
  .[3].roads.last_break == null and .[4].traffic.tick > .[3].traffic.tick)' target/props.jsonl
```

### Close the gate during a streamed delivery

Open **Live valley** without a file. Click the gate and choose **Close gate**: it
refuses while the gate is the only way through. Pause with **P**, zoom out
and choose **Draw road**. Click graded, dry
ground to lay out a new centreline. Click anywhere on the pavement to snap
to its centreline, or near a path junction to snap to it. An isolated road
can be extended later, but it cannot take a door off its existing network,
even before dispatch. The line follows the pointer. A blocked point shows a
cross and a reason; clicking it adds nothing. Fast clicks are checked in order;
a refusal stops the queued stroke with a notice. **Backspace** or **Ctrl+Z**
removes the last point while drawing. **Esc** discards the draft. Double-click
the last point or press **Enter** to build the confirmed points, excluding
any unclicked hover. The viewer names new roads `road1`, `road2`,
and so on. Each can have 2–32 points, up to 16 roads including the bake.

Click the road for **Close road** or **Reopen road**. A closed road is open
ground, also in front of a door on it. A closed crossing has only water under
it: whoever is on the deck walks over, and the next go round the river. The drive control
`{"op":"control","control":"select_road","id":"pass"}` selects the same road.
In `--regions --navigation`, `preview_road` takes `id` and `points` like
`road`, starting with one point. See `refusal` before extending it.
The delivery runs while aiming. Only applying a change holds the tick; the
camera stays interactive. If an edit
would strand a load, the old layout and routes stay in effect. **End delivery**
keeps road edits for the next delivery, not for the next session.

The [closure trace](../tests/traces/streamed-closure.jsonl) draws a bypass
west of the houses, closes the gate and resumes play. Capture 4 shows two
grain carriers taking the bypass. They are past the fork when the gate
reopens, but return empty on the main road in capture 6. Both then haul a
load over that road, and all the grain and flour has arrived in capture 7.

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < tests/traces/streamed-closure.jsonl > target/closure.jsonl
jq -se 'all(.[]; .editor_error == null) and
  ([.[] | select(.png_base64)] |
   (.[0].roads.last_edit.stranded[0].tickets | length) == 2 and
   .[1].roads.last_edit.rerouted[0].ids == [0,1] and
   (.[2].regions.pins | length) >= 2 and .[3].roads.gates["watch-gate1"] and
   (.[4].roads.gates["watch-gate1"] | not) and .[4].roads.last_edit.past_fork[0].ids == [0,1] and
   ([.[-1].traffic.supply.requests[] | select(.good == "grain" or .good == "flour") |
     .delivered == .units] | length > 1 and all))' target/closure.jsonl
```

On the navigation package, compare the route to the mill with the gate
closed and open. Only the detour passes west of the houses.

```sh
{
  echo '{"op":"road","id":"west","points":[[136,15],[136,19],[125,19],[125,-26],[136,-26]]}'
  echo '{"op":"gate_closure","id":"watch-gate1","action":"close"}'
  echo '{"op":"route","from":"plot1","to":"plot2"}'
  echo '{"op":"gate_closure","id":"watch-gate1","action":"open"}'
  echo '{"op":"route","from":"plot1","to":"plot2"}'
} | "$bin" --regions --navigation "$dir/river.sqlite" |
  jq -se '.[1].closed and any(.[2].via[]; .at[0] < 130) and
    (.[3].closed | not) and all(.[4].via[]; .at[0] > 130)'
```

### Cross three kilometres

For work specifically on scale, substitute [long-range](../scenes/long-range.jsonl)
for `range.jsonl` in a fresh bake. Open the SQLite file with `--viewer`
or use the [long-range driver trace](../tests/traces/long-range.jsonl).
**F4** shows the working set as you pan the 3,072 m square.

### Deliver stock across an unloaded pass

Request navigation **both** when baking and when opening. This four-home
[delivery](../tests/terrain/pass-supply.jsonl) needs no camera or `focus`:

```sh
dir=$(mktemp -d)
jq -c '.recipe.homes=4' scenes/range.jsonl > "$dir/pass.jsonl"
"$bin" --bake-regions --navigation "$dir/pass.jsonl" "$dir/pass.sqlite"
"$bin" --regions --navigation "$dir/pass.sqlite" < tests/terrain/pass-supply.jsonl
```

Read `custody_trace` at the seam: one crew carries ore while coal waits
at its source. At the end `supply_plan` should show a bar at `plot2` and
coal at `plot4`. Use `probe` for physical samples outside the view and
`forecast`, `travel` or `traffic` to isolate a route before adding stock.

## Walks, traffic and supply

### Replay a walk

`travel`, `traffic` and `supply` each start a new trial at tick zero.
`step` advances 0–3,600 ticks at 60 Hz. `clear_motion` ends the
delivery and keeps the layout: whoever is out walks home. Append `{"op":"step","ticks":600}` to the
[walk](../scenes/walk.jsonl) to finish the bakery approach. Check `status`,
`position` and any hit, not just the planned points. `pose` shows foot contacts.

### Compare two door-to-door routes

`forecast` predicts arrival or first contact without starting a trial.
Send this on the courtyard before and after a move. Change `forecast` to
`travel` to walk it. Speed is 0.1–120 m/s, width 0.1–2 m and height 0.5–3 m.

```jsonl
{"op":"forecast","route":{"between":{"from":"bakery","to":"mill"}},"speed":2,"width":0.6,"height":1.8}
```

For an uncommitted site replacement or road removal, use
[`candidate_route`](../tests/traces/candidate-route.jsonl) for a new trip
and [`candidate_impact`](../tests/traces/candidate-impact.jsonl) for active
legs. Committing a layout edit can end the trial. A connected path alone
doesn't guarantee a loaded carrier fits.

Start the route trace with just the diversion map. For the impact trace,
load the whole scene so the convoy is already moving.

```sh
{ head -1 scenes/diversion.jsonl; cat tests/traces/candidate-route.jsonl; } | "$bin"
cat scenes/diversion.jsonl tests/traces/candidate-impact.jsonl | "$bin"
```

### Queue a group

Replay [Send 50](../tests/traces/highroad.jsonl) with `--drive scenes/highroad.json`.
In a session, `traffic` takes `flows` with `from`, `to`, `count` and
`interval_ticks`. `census` reads queues and arrivals without the agent list;
`step_census` advances traffic and returns those totals.

### Follow individual work orders

[Shift](../scenes/shift.jsonl) adds preparation and timed work to a flow.
Check `{"op":"resident","id":0}` after stepping. Reaching the door isn't
finishing the job. IDs and lane numbers start at zero.

### Compare local and shared mills

[Town](../scenes/town.jsonl) sends each ward to its local mill. To try
shared mills, change each group of four flows to the same `to` destination
(`mill-4`, `mill-8`, `mill-12`, `mill-16`). Compare completed work at the
same tick, not the number of people on the road.

### Haul crates through a tight entrance

Add `"cargo":"crate"` for a 0.8 m clearance envelope. Try the
[haul trace](../tests/traces/haul.jsonl) with `--drive scenes/village.jsonl`.
Increasing the mill depth widens its west entrance. Watch the lane's
`manifest` move from carried to delivered.

### Make the return trip

[Shuttle](../scenes/shuttle.jsonl) uses `trips` to send the same people
back empty for more cargo. A traffic manifest counts these trips; use
`supply` when a transfer must debit and credit actual site stock.

### Dispatch from finite stock

[Supply](../scenes/supply.jsonl) pairs crews with home sites, stock and
requests. `restock` adds goods; `reorder` adds demand. Inspect `custody_trace`
to distinguish reserved stock, cargo in transit and destination credit.
When everyone is home and machines are idle, `supply_plan` exports the stock
and remaining work for a new trial.

### Run a production chain

In [production](../scenes/production.jsonl), follow grain to the mill, flour
to the bakery and bread back to the store. The second batch needs more
fuel. Use **Add 1 fuel at bakery** and resume with **P**, or replay
[the controls](../tests/traces/production.jsonl). To inspect a delivery:

```sh
{
  cat scenes/production.jsonl
  echo '{"op":"step_census","ticks":540}'
  echo '{"op":"custody_trace","since":0}'
  echo '{"op":"resident","id":0}'
} | "$bin"
```

### Share a single-file road

In [crossing](../scenes/crossing.jsonl) two crews need the same stair.
Watch `supply.yielding_crews` in the census. Set `right_of_way` to `false`
in the supply plan to see what happens when neither side yields.

### Divert a loaded convoy

In [diversion](../scenes/diversion.jsonl) choose **Hold convoy → Avoid
bridge → Release convoy**. This changes one leg, not the road. The
[driver trace](../tests/traces/diversion.jsonl) also shows that holding a
convoy doesn't pause the clock.

For a **live road closure** in the resident CLI, use an unrecorded session. This
[trace](../tests/traces/live-closure.jsonl) closes and reopens the authored
road called `bridge`. Look for carriers rerouted before the fork and others
already committed. This isn't yet a clickable bridge over water.

```sh
{ head -1 scenes/diversion.jsonl; cat tests/traces/live-closure.jsonl; } |
  "$bin" | jq 'select(.result=="road_closure")'
```

## Time, weather and physical edits

### Set resident time

Press **F6** or send `{"op":"set_time","minute":1020}` in a resident
session. A streamed package takes the same `set_time` op for its session
light and reopens at noon. Minutes run from 0 to 1439; default is noon. The edit doesn't
restart a walk. Compare the same camera at dusk and night.

The default valley's clock runs while you play, a day in 24 minutes, with or
without a delivery. `set_day_length` takes 4 to 240 minutes that divide 1440
evenly, or null to stop the clock, which keeps its length for the next start.
Other scenes start with it stopped; a saved plan keeps the rate as civil seconds
per simulated second in `environment.progression.rate`. See
[a progressing clock](../tests/progression.jsonl).

One continuous schedule lights the day. From 14:00 the sun sinks and warms, open
ground only gets darker until midnight, and the moon takes over from the low sun
at 18:30. Dawn is the same backwards, and the source goes once round the land in
a day. The F6 panel has buttons for six hours, and its values take typing.

The light and air follow the clock. `hold` fixes one part at a percentage while
the rest move on, and a null value lets it go. 100 is noon's own light, or the
authored haze and mist:

```json
{"op":"set_day_length","minutes":60}
{"op":"hold","quantity":"mist","value":150}
{"op":"hold","quantity":"mist","value":null}
```

The quantities are `sun` (and moon), `sky`, `lamps`, `exposure`, `mist`,
`haze`, `cloud`, `rain`, `wet`, `wind`, `wind_from`, `gusts` and `river`. For
`cloud`, `rain` and `wet` 100 is a covered sky, the hardest rain and soaked ground. For
`wind` it is 8 m/s, `wind_from` is in degrees clockwise from north, and `gusts`
is the share by which the wind rises and falls. At 100
`river` is as loud as its water makes it. Lamps burn through their own hours, or
all at the held level. In
the viewer the same names work as `control`, F6 has a row for each, and every
frame reply carries them in `environment`. All of it is in the plan's
`environment`. None of it moves a tick, a carrier or any stock.

### Listen to the valley

The river sounds where its water loses its fall: each stretch by its depth,
speed and drop, less with distance and duller from afar. The listener hangs over
the middle of the picture, higher the more land it shows. A pause leaves the
river running, in the picture and in the sound.
Settlement-scale water leaves room for nearby contacts; close water keeps its
surveyed force. This perspective profile is data in `sounds.json`.

Original sampled water replaces synthetic noise. Rain follows its actual
intensity; the standing roof, canopy, crown or deck over the camera's ground
target muffles it, even with a lifted roof. Wind follows weather strength.
On an exposed walkable road deck the listener stands above the deck, not on
the terrain below; roofs and upper floors still shelter the listener.
Sparse countryside calls give way to soft insects at dusk, retreating in rain
and strong wind. A hidden interface never mutes the world.

`listen` runs display frames as `advance` does and returns what was heard as a
WAV file. It opens no sound device, so `sound.output` says `No sound output`
under `--drive`.

```sh
{
  echo '{"op":"settle"}'
  echo '{"op":"control","control":"go_to","place":"Bridge"}'
  echo '{"op":"settle"}'
  echo '{"op":"listen","seconds":3}'
} | "$bin" --drive > target/bridge.jsonl
tail -1 target/bridge.jsonl | jq .sound
tail -1 target/bridge.jsonl | jq -r .wav_base64 | base64 -d > target/bridge.wav
```

`sound.levels_db` is each source's level in dB below full output, before the
volume, and null where its target is silent (a sparse call can be between
calls). Measure the decoded WAV for actual RMS and peaks. The mix turns very loud water down as a
whole, so the falls stay clear of the output's ceiling. `sound.faults` counts samples that
were no number and were left out; it should be 0. As controls:

```json
{"op":"control","control":"sound","on":false}
{"op":"control","control":"volume","percent":40}
{"op":"control","control":"hold","quantity":"river","value":0}
```

F6 has the same switches. Without a sound device the viewer runs on and the
panel says `No sound output`; turn **Sound** off and on to look for one again.
[sounds.json](../assets/sounds.json) holds reusable sample bindings, gains,
loop overlaps and cue cooldowns; [audio provenance](../assets/audio/README.md).
Nearby movement of the valley's people, running construction/repair and
observed damage contacts use the same mixer. No enemy footsteps or remote
unseen contacts reveal current enemy positions. `sound.triggers` counts played
step, work, impact and break cues; pause leaves those counts still. Loading,
seeking, a recovered sound device or unmuting does not replay old cues.
Master-off and zero volume use a short, click-free fade under 0.1 seconds,
separate from the slower camera/source transitions. Hostile part contacts
require the actual struck part to be on screen and physically unobstructed,
including by other parts of its own site, also while a broken page reloads.

[Environmental listening](../tests/traces/live-listening.jsonl) records normal
movement, 24 seconds of river, hidden HUD, outdoor/covered rain, lifted roof,
wind, dusk/night, mute, volume and distant/overview listening in the default
valley. [Contact listening](../tests/traces/live-listening-actions.jsonl) records
a visible gate contact, a paused tail, an offscreen contact, and actual repair
work at settlement and close zoom. Run either with `STRATEGY_DRIVE_HZ=10`,
decode each `wav_base64`, and compare `sound.triggers`, `sound.faults` and RMS.

### Set a resident weather preset

Opt in on the map first. Wind is `[east,south]` in cm/s; rain is in
thousandths. `set_weather` replaces all three fields without advancing time.

```sh
{
  head -1 scenes/production.jsonl | jq -c '.plan.environment.weather={seed:0,wind_cm_s:[0,0],rain_permille:0}'
  echo '{"op":"set_weather","weather":{"seed":7,"wind_cm_s":[-800,800],"rain_permille":1000}}'
  echo '{"op":"inspect"}'
} | "$bin" | jq 'select(.result=="snapshot") | .environment'
```

`rain_sample` with `at:[x,y,z]` says whether the rain falling now, slanted by the
wind, reaches a point, and what stands over it. The live valley hears rain
and wind from this same environment state.

One wind moves everything that moves in it: tree crowns, the grass, swells on
the river, hanging signs and awnings, clothes, chimney smoke and the slant of the
rain, so a gust crosses them all in turn. Ground in the lee of a wall stays dry
under slanted rain. A chimney smokes while its hearth burns, 5:00 to 23:30, also
over a roof lifted off for the camera. Like the river, all this goes on moving in
the window while the valley is paused; a `capture` shows it as of its tick. To
compare a calm with a strong wind from the west:

```json
{"op":"control","control":"hold","quantity":"wind","value":0}
{"op":"control","control":"hold","quantity":"wind","value":100}
{"op":"control","control":"hold","quantity":"wind_from","value":270}
```

In `assets/parts.json` an element with `hangs` is cloth that flutters below that
height. In `assets/props.json`, `swings` names a part of a prop that turns as a
whole about a hinge, such as a sign's board with its picture; once anything of the
prop is broken, what is left of it hangs still. A `smoke` item lets out smoke while the fire it names, a part with a light,
stands on the same site and burns by its hours, however the lamps are held. A
villager's block with `hangs` is loose cloth.

`"course":"afternoon shower"` names a day in `assets/weather.json`, whose clouds
and rain then come and go with the clock; `rain_permille` is how hard its showers
get. A course is any number of spells, each a minute with a share of cloud and of
rain, and the wind with where it comes from and its gusts, or none for a clear day. The plan and the save name the course. The default
valley follows that one: clear until 13:00, a shower from 15:00 to 18:00. Rain soaks open ground in
about twenty minutes at its hardest, and it dries over the next four to eight
hours. Setting the time shows the ground as a day of that weather leaves it.

Whatever stands over a spot keeps it dry: a roof, a canopy, a deck, an arch or a
crown. A lifted roof still does, and a broken one doesn't. To see rain at noon:

```json
{"op":"control","control":"hold","quantity":"cloud","value":100}
{"op":"control","control":"hold","quantity":"rain","value":100}
{"op":"control","control":"hold","quantity":"wet","value":100}
```

### Compare a cutaway with a physical edit

Load [workshop](../scenes/workshop.json) with `map`. Compare
`{"op":"capture"}` with `{"op":"capture","cutaway":"hall"}`. Lifting a
roof (**L**) hides it from that camera, not from light or rain. Closing
the hinge moves the actual door.

### Test passage and rain cover

Try the same entrance open and closed. `hit` identifies a blocker,
`vertical` and `driven` identify cover. For another point use `shelter`
with `at:[x,y,z]` and optional horizontal `drift` per metre of fall.

```sh
{
  for angle in 90 0; do
    jq -c --argjson a "$angle" '.sites.hall.door_angle=$a | {op:"map",plan:.}' scenes/workshop.json
    echo '{"op":"doorway","id":"hall","width":0.6,"height":1.8}'
  done
} | "$bin" | jq 'select(.result=="doorway") | [.hit.part,.vertical.part,.driven.part]'
```

### Break a building in a resident session

`break` takes a part out of a building, a wall piece or a prop such as
`hut/flowers` and replies with what came down with it. The damage is part of the plan that `inspect` returns.
Compare the cover over the back of the room before and after:

```sh
{
  echo '{"op":"site","id":"hut","center":[0,0],"size":[7,6],"door":"south",
    "wall_height":3,"roof_rise":2.5,"construction":{"roof":"gable","front_bay":"window",
    "side_bay":"window","plaster":"lime","tile":"tile"}}' | jq -c .
  echo '{"op":"shelter","at":[-2,2.4,-1.5]}'
  echo '{"op":"break","id":"hut","part":"wall_back"}'
  echo '{"op":"shelter","at":[-2,2.4,-1.5]}'
} | "$bin" | jq -c 'select(.result != "applied") | .dropped // .cover.part'
```

## Saves and slots

A resident save needs a named revision, the same executable that published
it and a recorded traffic or supply trial. Keep the revision immutable.
This example saves a delivery and reopens it paused in a new process:

```sh
root=$(mktemp -d)
mkdir "$root/mill"
head -1 scenes/production.jsonl > "$root/mill/plan.jsonl"
echo '{"op":"describe_scenario","revision":"mill"}' | "$bin" --scenario "$root" |
  jq -e '.manifest' > "$root/mill/manifest.json"
play='{"op":"open_scenario","revision":"mill","record":true}'
{
  echo "$play"
  tail -1 scenes/production.jsonl
  echo '{"op":"step","ticks":540}'
  echo '{"op":"save_slot","slot":"grain","expected_revision":0}'
} | "$bin" --scenario "$root" | jq 'select(.result=="saved") | {revision,target}'
{
  echo "$play"
  echo '{"op":"open_slot","slot":"grain"}'
  echo '{"op":"custody_trace"}'
} | "$bin" --scenario "$root"
```

Check the loaded tick and who holds the grain. After closing the writer,
open a private copy with `"$bin" --viewer --slot "$root" mill grain` or
`--drive --slot` with the same arguments. Viewer playback doesn't save back.

- **Manual slots:** create with `expected_revision:0`. To update, open
  the slot and supply its last returned revision. One writer owns it at a time.
- **Journal or checkpoint:** the journal replays a bounded command history.
  Add `"checkpoint":true` to `save_slot` to resume supported trials without
  the full prefix. For clock progression, time or weather edits, or distance
  tracking, save a plain replay before the journal fills.
- **Recovery:** add `"recovery":"create"` to the recording `open_scenario`.
  Use `recovery_status` and `flush_recovery`, then `"recovery":"resume"`
  on a later open. Recovery doesn't advance the manual slot. Manual saves
  during recovery require `"checkpoint":true`. See
  `"$bin" --scenario --schema` for the session commands.

These slots don't restore an applied script.

### Start a game with its own people, stock and script

What a new game starts with is data. **Scenario → New game** lists the starts
of [`starts.json`](../assets/starts.json), then the published valleys. The first
start is what the viewer opens on. Each has a name, a script as in
`apply_script`, and an opening: commands of the live valley that are carried
out once, in their order, before the first tick. A name that could be the id of
a revision is refused.

An opening takes the orders of a player, such as `put_person`, `restock`,
`set_need`, `duty`, `send` and `gate_closure`, the layout edits of a player,
such as `wall` and `place_site`, and `set_time` and `set_day_length`. It takes no
`hold` and no script. **A siege on the river** closes the settlement so, with
three lines of stone wall. The land that the viewer opens on has none of them.
Somebody whom it sends somewhere counts as told by the player. A gate that it
shuts is shut from the start, and undo does not open it. If one of its
commands is refused, the game does not start, and the message names it. A load
does not carry out an opening. The weather is the same for every start.

A rule that is applied on the very minute at which it acts does not act on it.
The siege therefore opens at 05:59, and its households eat from 06:00.

`tests/traces/live-siege.jsonl` and `tests/traces/live-siege-batch.jsonl` pick
**A siege on the river** in the panel and look on until 18:00, when the mill has
a batch under way. Then each sends people to the gate by one group order, shuts
the gate at 19:00 when they stand there, and plays past the next dawn. Once the
raiders broke a panel, all who were called go to the street by one order of the
rule and meet them there. The first run calls the miller too: House 1 goes short
of bread from half past seven, and the panel stands again before seven. The
second lets the batch finish: it has one fewer at the gate, more of the village
fall, and the repair takes an hour longer. A minute or a few metres change who
falls in either. Whoever is called before the break leaves a post outside the
street for this, also who is still on the way or was shut in by the gate.
Whoever carries the mark `stay` does not, and what the player orders after the
break stands. A break counts from 22:00 on: the news does not say who broke a
part, so one that the player breaks in the evening moves nobody. Both look and
take their pictures at the same ticks from the same camera. They put nobody on
the ground, and set no stock, hour, weather or script:

```sh
for run in live-siege live-siege-batch; do
  STRATEGY_DRIVE_HZ=4 "$bin" --drive < tests/traces/$run.jsonl > target/$run.jsonl
  jq -c 'select(.people) | [.minute, (.traffic.supply.needs[] | select(.site == "plot4").missed), (.losses.fallen // [] | map(.name)), (.losses.broken // [] | map([.site, .now]))]' target/$run.jsonl
done
```

### Read what the night cost

**Scenario → What was lost** lists who fell, what broke and which work stands
still, over the last 6, 12 or 24 hours or since the valley began. A name leads
to the person or the site. Whoever has neither house nor work in the valley, as
a raider, is listed apart. The list stays in a strip that no other panel is in,
and is one line where there is little room. The 256 latest falls and breaks are
kept. An answer that reaches back past them says so, and so does one that
reaches into a save from before they were kept.

`{"op":"show_losses","since":720}` asks an engine the same, and `control`
`show_losses` opens it in the viewer. `since` is in minutes of the valley's
time: the siege starts at 05:59, so 720 is its first 17:59. `inspect` has the
open answer as `losses`. `tests/traces/live-dawn.jsonl` sends the bread maker to
the gate and shuts it at dusk, so that the raiders break a panel of the
palisade. It reads the answer that night and the next morning, reads both again
after a load from that night, has a script open it, and looks once more when
the panel stands again:

```sh
STRATEGY_DRIVE_HZ=4 "$bin" --drive < tests/traces/live-dawn.jsonl > target/live-dawn.jsonl
jq -c 'select(.people) | [.minute, .losses]' target/live-dawn.jsonl
```

### Publish a valley with its script

A revision of a valley is a directory with a `generate` recipe in `plan.jsonl`,
the script a new game starts on in `rules.luau`, and a manifest. Without a
script it starts on the built-in rule. The lines after the recipe in
`plan.jsonl` are its opening. `describe_scenario` runs the strict checker, so a
script that fails it is not published:

```sh
export STRATEGY_DRIVE_CACHE=$(mktemp -d)
root=$STRATEGY_DRIVE_CACHE/strategy-engine/revisions
for name in one-carrier changed no-script own-script; do
  mkdir -p "$root/$name"
  cp scenes/river.jsonl "$root/$name/plan.jsonl"
  [ $name = no-script ] || cp assets/scripts/one-carrier.luau "$root/$name/rules.luau"
  [ $name != own-script ] || echo '-- of its own' >> "$root/$name/rules.luau"
  echo "{\"op\":\"describe_scenario\",\"revision\":\"$name\"}" | "$bin" --scenario "$root" |
    jq -e .manifest > "$root/$name/manifest.json"
done
echo '-- edited later' >> "$root/changed/rules.luau"
STRATEGY_DRIVE_HZ=4 "$bin" --drive < tests/traces/live-revision.jsonl > target/live-revision.jsonl
jq -c '[.traffic.tick, .script.began, .script.running.name, .script.as_began, .editor_error]' target/live-revision.jsonl | uniq
```

In the viewer: **Scenario**, **New game**, a revision, **Start new game…**. It
asks first: the valley being played is left, and what was not saved of it is
lost. The script panel names the rule in force and what it came from: the
revision, or the save that was loaded. As a control: `{"op":"control","control":"new_game","revision":"one-carrier"}`,
or the name of a start that comes with the game, with null for the first. The
new game is built beside the running one, which goes on if a check fails. The
viewer looks for revisions in `strategy-engine/revisions` under the user data
directory, beside its saves. A revision only says what a new game starts on; it changes no save.

### Save the live valley

In the default viewer, open **Scenario**, pick a slot and use **Save** or
**Load**. The typed controls do the same under any slot name:

```sh
{
  echo '{"op":"settle"}'
  echo '{"op":"control","control":"save","slot":"slot1"}'
  echo '{"op":"advance","frames":600}'
  echo '{"op":"control","control":"load","slot":"slot1"}'
  echo '{"op":"settle"}'
} | "$bin" --drive | jq -c 'select(.slot) | .slot'
```

The reply names the slot, plan revision, seed and tick. A `--regions
--navigation` session takes `save_slot` and `load_slot` with `slot`, and keeps
its saves in `saves/` beside the package. The viewer keeps them in
`$XDG_DATA_HOME/strategy-engine/saves`.

A save holds the valley as it stands: everyone and where they are, crews,
walks, loads, stock, needs, blows, news told and untold, the clock, and the
layout edits. Loading takes the edits again on a copy of the package beside the
running valley, reads the rest back and plays nothing again, so a save still
loads after a rule or the engine changed. The orders of the delivery are in it
as a record. Saving first waits for whatever is still being looked at, and
keeps what the slot had unless the new save reads back as it was written.
Another seed, changed land, a building or road that no longer fits, or a save
that does not add up is refused with the reason, and the running valley stays
as it is. So is a save from before saves held state.

`src/state.rs` says how each struct states what a save keeps of it. A new field
on one of them needs one word there: `kept: field = value`, with what an older
save gets, `made` with the call that makes it again, or `passing` if a save has
to wait for it. A field that goes is named under `gone`. Neither raises
`FORMAT` in `src/regions/saves.rs`. A new thing that lasts gets an order before
the one save of `a_busy_valley_plays_on_from_one_save`, not a save test of its
own. Only one with another moment that is worth a stage goes into the long form
as well, which takes minutes, is ignored, and is run by the gate with the filter
`a_busy_valley_plays_on_from_a_save_as_if_it_had_never_been_saved`.

## Let time run

**Play** runs the clock until you pause it. With no delivery it moves the time
of day alone. A delivery that starts, ends, is done, short or stuck leaves the
clock as it is; the status says which. Only a window that loses focus and a
renderer that stalls pause it by themselves, and a loaded save opens paused.

```sh
STRATEGY_DRIVE_HZ=10 target/release/strategy-engine --drive < tests/traces/live-clock.jsonl > target/live-clock.jsonl
jq -c '[.playing, .speed, .minute, .traffic.tick, .traffic.status]' target/live-clock.jsonl | uniq
```

A session's `step` takes exactly the ticks it is asked for. A run that should
end with the work names a tick, or steps until `status` says so.

## Let people use up goods

A need is a person's. Their kind says which good, how many units and how often
(`needs` in `assets/villagers.json`; an empty list for nothing), and the house
they live in serves it, also while they are out. Each has a clock of their own
and keeps it wherever they live; those of one house take turns. What the house
has they take, and what lacks goes on record by person. Whoever has no house is
served by nothing, and that is on record too. Whoever falls needs nothing more.
A building that houses nobody can still use up a good by itself (`uses` in
`assets/roles.json`, or a control), as nobody in particular.

Work follows what is asked. **Start work** orders so many meals for each person
(`ahead`), whatever lies in the house already. From then on a house asks to have
that much there or on the way, and never less than one of them takes at once.
Below that the order that brings the good grows by what lacks. So does the order
of whoever then lacks an input, up to a place that has it or has nobody to ask.
With nobody to eat there it asks for nothing: once the last of them has fallen
or moved away, only what is on its way still comes. After **Stop** what was
ordered still does. A process works while its good is asked for, with inputs for at most
`makes.batches` batches on hand and on order. With nothing asked it rests, and
its card says so. The same holds for a plan given to `supply`.

Everybody eats, by their kind or by the rate set at their house. A plan made by
hand (`supply`, **Deliver 2 …**) that does not say `"feeds":true` gives nothing to
those who live somewhere when it starts, beyond a rate that it or the player
sets there. That holds only while they live in that house: whoever loses it, and
whoever moves in later, eats by their kind. The next **Start work** feeds
everybody.

A rate set at a house, by its card, a control or a script, is what **each person
who lives there** takes instead of what their kind says. It holds for whoever
moves in. Four people at one loaf every 14,400 ticks eat one every 3,600. A change
scales the wait each has left, so a script that sets it every tick puts no meal
off.

What is asked for is not in a save: each load works it out. In a save from
before work followed demand, a process that had made all its batches goes back
to work if its good is asked for. In one from before a need was a person's, a
house ate as one: those who live there now share that out, each as much less
often as there are of them, and the first of them is due when the house was.
In a house that used up nothing they still take nothing. Whoever loses their
house, or has none, eats by their kind and goes short for want of one.

```sh
STRATEGY_DRIVE_HZ=10 target/release/strategy-engine --drive < tests/traces/live-needs.jsonl > target/live-needs.jsonl
jq -c '[.traffic.tick, .traffic.status, .unmet.latest[-1]]' target/live-needs.jsonl | uniq
```

The trace takes the store's carriers off the job until the house has eaten its
bread, reads the lack on the roof, on the card and in the custody list, and
puts them back. The next loaf is on order by itself, so `feed_the_short` hears
the lack and adds nothing; the card's button adds one. The bakery gets fuel,
and its bread goes first to the houses that have had none.

`tests/traces/live-two-days.jsonl` plays into the second day at 4 Hz with no
script: the houses eat what is made meanwhile, the grain runs out and an order
is refused, and a restock and the miller's return each start the work again.

`tests/traces/live-own-needs.jsonl` removes a house: nothing is brought there any
more, and its people go short by name for want of a house. Then somebody falls,
and their house asks for one less.

- **On the map:** a pip over the roof for each unit, up to five. When the site
  went short the empty pip has a gold ring and the name says what it needs,
  until enough of it is there again.
- **On the card:** how many people take how much and how often, and how many
  units the house asks for, with **Less**, **More**, **How often** and
  **Stop**, and **Use up…** for another good of the delivery. A short site
  says what it waits for. **Order +1** asks for one more unit from where the
  good lies to spare. With none to spare it is taken and waits, but refused if
  some lies where nobody carries it out: it says where. Where no request brings
  the good, a new one comes from the nearest place by road that has or makes it,
  or the refusal says what is missing.
- **On a person's card:** what they need, or what they went without and when.
- **In the custody list:** each lack with its tick, person, site and good, the request
  that should have brought it, the request where the goods stood still, and why.
  A delivery keeps the latest 256 and says how many came before them. A
  delivery has at most 256 pairs of a site and a good that is used up there.

As a control: `{"op":"control","control":"set_need","site":"plot4","good":"bread","schedule":{"units":1,"ticks":14400}}`,
for each of those who live there, with a null `schedule` to end it, and `{"op":"control","control":"order_good","site":"plot4","good":"bread","units":1}`
for **Order +1**; `reorder` adds to a request by its number. **Restock +1** and **Add 1 …** are `{"op":"control","control":"restock","stock":{"site":"plot4","good":"fuel","units":1}}`,
and a road's **Close road** is `{"op":"control","control":"close_road","id":"stairs","action":"close"}`. A `--regions --navigation` session takes
`set_need` with the same fields, and a script `order.set_need(site, good, units, ticks)`,
where 0 units end it, at a house for each who lives there too, and `order.good(site, good, units)`, refused as the button is. A supply plan lists its own under `needs`.
**End delivery** is `{"op":"control","control":"end_delivery"}`, and **Deliver 2 …**
is `supply` with a `plan`.

## Apply a script during live play

A script decides how many units each crew loads, or hears of each load that
comes in and orders more, or both. `cargo build` makes the strict type
checker, `dispatch-check`, beside the engine; it is C++ and needs clang.
`cargo run` alone builds only the engine: without the checker the valley plays
by the built-in rule and the panel says what is missing. An engine copied
elsewhere needs `dispatch-check` copied with it, or its absolute path in
`STRATEGY_DISPATCH_CHECK`.

```sh
cargo build --locked --release
STRATEGY_DRIVE_HZ=4 target/release/strategy-engine --drive < tests/traces/live-script.jsonl > target/live-script.jsonl
jq -c '[.traffic.tick, .playing, .script.running.name, .script.refused.reason, .editor_error]' target/live-script.jsonl | uniq
cargo test --locked --test luau_binding -- --include-ignored
```

The trace applies `one_carrier` mid-delivery, then a script that returns a
test instead of a number: it is refused and the carriers walk on. In the
viewer: **Scenario**, **Crew script…**. As a command:
`{"op":"control","control":"apply_script","script":{"named":"one_carrier"}}`,
with `{"source":"…"}` for any other text or `"built_in"` for the engine's own
rule. A `--regions --navigation` session takes `apply_script` with the same
`script`. The reply's `script.running` holds the exact text applied, its
identity and the tick it took over at.

### Write a rules module

A script returns one table: `version = 2` and the handlers it wants. The panel
lists every handler, question and order with its types under **What a script
can use**; they come from the rows in [`src/dispatch/api.rs`](../src/dispatch/api.rs).
[`keep-stocked.luau`](../assets/scripts/keep-stocked.luau) uses one of each:

```lua
--!strict
return {
	version = 2,
	arrival = function(event, ask, order)
		if event.serves ~= "work" and ask.stock(event.site, event.good) < 2 then
			order.reorder(event.request, 1)
		end
	end,
}
```

- **Language:** all of strict Luau, but no library: no clock, randomness, files
  or `math`. The module starts afresh for each call, so it keeps nothing
  between ticks. Don't loop over a table keyed by tables or functions: its
  order isn't fixed, so a replay could decide otherwise.
- **Budgets:** 32,768 steps for the loads of a tick and as many for its news,
  64 of them for a question or an order that looks something up, and 6,144 for
  one that searches the land (`way`, `send`, `good`, `call_off`, `gate`, `road`,
  and `duty` back to work), so five searches fit in a tick. `repair` costs two of
  them, so two parts are ordered on a tick. A third is left out and the player
  is told; the first two are taken, and a script that goes by `broken` orders
  the rest at its next looks. `sight` costs 1,024, and `seen` as much and 4 more
  for each square metre that it looks over. Taking someone off the job is
  only a look: a muster of six takes all six off and sends five on one event,
  the sixth on the next, while `group` takes 1,024 for each one beside the
  first, so twenty go at once, and `"hold"` costs 64 for any number. `strike`
  costs a search, and 64 to stop or at sight. Hearing a blow costs
  only the handler's own steps: twenty that land in one tick took a script that
  looks at each of them 240. An order that is not the script's to give costs 64,
  whatever it is. Each value in an answer costs one more. A 1 MiB heap
  and 32 KiB of text.
- **Events:** `arrival` is a load that came in, and `serves` says what for: a
  building's own `need`, a `batch` of a workplace, a piece of `work`, or
  `stock`, which is any other order. `unmet_need` is a good that somebody
  was to use up and did not get: the `person`, and the `site` they live in, which
  is nil for whoever has no house. A site's own use has no `person`. [`feed-the-short.luau`](../assets/scripts/feed-the-short.luau)
  answers the second with a reorder. `tick` is time that has passed: the module
  states `every`, at least 60 ticks, and hears of each tick that divides by it,
  with the minute of the day. Ticks are the delivery's own and start at 0 with
  each. With no delivery they count for whoever is out on the ground; with
  nobody out either, nothing is heard. `time` is the valley's own, in civil
  minutes, and goes on across deliveries.
- **`sighting`** is somebody who comes home and tells whom they saw: `by`, the
  `site`, and `people`, each with kind, place, `seen` and `told` (as `time`)
  and `age` in minutes. It comes once for each teller, on the tick it is told
  and before `tick`, and only for people seen later than the valley knew. Two
  who tell on one tick are heard by id, on one budget. Whoever keeps an eye on
  somebody from a door that takes reports tells it anew at each look, so check
  who is off the job already. No event says that someone saw something and has
  yet to tell it, or that their news was lost.
- **Who knows what:** a module's own handlers speak for the valley, that is for
  every kind that can `tell` in `assets/villagers.json`. They know those people
  as they are, and of anybody else only what somebody came home and told. To
  move people of another kind a module adds a voice for them:
  `voices = { { kinds = { "stranger" }, tick = ..., strike = ... } }`. A voice
  knows its own people as they are and nobody else, hears of time and of blows
  by them, on them or on what stands, and orders only them. Nor can the valley's
  handlers order whoever is not their own, or have somebody strike a person who
  was only told of. A module has at most four voices, each kind in one.
  They share the steps of a tick, the valley's handler first. Nothing passes
  between them in the script, and the orders of each stand or fall by
  themselves. Whoever was not told of is answered as an id that never was, and
  the reasons that `way` and `group` give a voice name nobody but its own; the
  player reads them in full. That an order was refused can still come of
  somebody unknown who is in the way. What stands (`part`, `way`) is known to
  every voice; what is in store only to the valley's.
- **`strike`** is a blow that landed: `by` whom, the `person` or the `site` and
  `part` it hit, the `harm` it did, what is `left` of what they take
  (`takes`), and the `outcome`: it `holds`, a part `breaks`, a person `falls`,
  or a part `gives`, which can take no more and comes down once nobody is under
  it. `by` and `person` name only the voice's own people, and are nil for anybody
  else, told of or not: that a scout once told of them does not say where they are
  now. Of such a person `harm`, `left` and `takes` are nil too: whoever struck
  them only sees the outcome. Of a
  blow between two others it hears nothing. No blow lands then, so `ask.part` tells when it is down. The handler is
  called once for each blow, in the order they landed, after all of that tick
  have, so every question finds things as all of them left it. A blow whose
  target an earlier one took does not land, and a refused order is no event.
- **Questions:** `stock`; `part`, what is `left` of a part of a site and how
  much it `takes` when whole, or nil if it is down or its site is gone; `building`,
  whether a building with a door stands at a site; `people`, everyone by id with kind, home, work and
  what they make there, also those only out on the ground; `person`,
  where someone is, what they are doing, whether they have an order to strike
  (`strikes`), and `told_by`, who last told them what
  to do in this delivery, as their card says it: `player` or a script's name,
  and `told_at`, the valley's time of that, as a gate's `since`.
  One script runs at a time, so that script is the one that asks or one that
  ran before it. Of somebody only told of, `person` has the place they were seen
  at, its `age` in minutes, `gone` once that place was seen empty, and nothing
  else, and `people` only id and kind; `way`, how many metres someone (or anyone from the door of a
  building) would walk to a building or a point, or why they cannot, from where
  they are or were last seen, by the
  search that draws the player's preview. The first
  answer without a way is dear: it goes through all the land they can reach.
  That is kept until the layout changes, so the next ones cost next to nothing.
  Where people stand in the way it is kept until any who stand about change.
- **Questions about what is known** read the records behind the player's Map,
  never where people are: `sightings`, everyone the valley was told of, newest
  first; `ground`, how many of the 8 m squares within so many metres of a point
  were told of, how long ago, and who was last seen there. What somebody has
  yet to tell no script can ask.
- **`places`** is every place at a job in this delivery: the site, what it
  `makes` or nil for a carrier's, `who` has it, who `comes` to it after a trip,
  and whether it is `free` or its holder `yields` it, being off the job. A
  place whose holder fell is free. Only the valley's handlers can ask for it.
  `people` says whose kind `can_work` and `can_carry`, so a script needs to
  name no kind.
- **Questions about work and ways:** `broken`, every part that can go up again,
  with the `order` for it if there is one; `works`, every order for work of
  this delivery with its `phase`, how much came of what it `takes` and who
  gave it, also once it `stands` or is `cancelled`, which no event tells;
  `shut`, every shut gate and the closed road, with who shut it; `passage`,
  whether one gate or road is `open`, who last shut or opened it and `since`
  when, or nil if there is none. An Undo counts as a change of it, and gives
  the word back to whoever had it before. So an open gate with a `since` from
  before some news is one that could not be shut on it, and one with a later
  `since` was opened: leave that alone.
- **`losses`** is what was lost since a time of the valley, as `event.time` has
  it: `fallen`, each who fell, with their `kind` and the work and the home they
  left; `broken`, each part that broke, whether it is `down`, `up` again or
  `gone` with its site, and the `order` that repairs it; `still`, the work that
  is asked for and stands still now, and why. As with blows, `who` names only
  the valley's own, and of others it lists only those whom its own people struck
  down. That time goes on across
  deliveries. `order.show_losses` opens the answer for the player, by the
  command that their buttons give. It is no order to anybody and is not logged.
- **`sight`** is how one point looks now to a person or from a tower, as
  `{"op":"sight"}` answers it. The light and the land are those of the event's
  tick, so it is the same at any speed. Whom they see there comes with their
  next report, as a `sighting`. A tower reports nobody: there is no one on it to
  bring the news. Whoever has fallen sees nothing. `seen` is what stands in a
  person's view within so many metres, by the ids that `sight` gives what is
  behind: what hides the most of that ground first.
- **Orders** are the player's commands and go into the same log. The orders
  given on one event are taken together or not at all, and hold from the next
  tick. What is heard later on the same tick finds them given already. `duty`
  takes someone off the job or puts them back, and `send` sends whoever is off
  it. `strike` has somebody strike a person or a part of a site, or stop. With a
  list of kinds, `order.strike(id, { "villager" })`, they strike whoever of these
  they see. A part is an errand within the order they had: once it is down they
  strike at what they did before without another order. A list of kinds is for
  a voice that knows nobody else: it is given no id, place or number of them,
  and only hears what came of its own people's blows.
  `employ` gives somebody a place at a job, that of the person named last if
  they are off it. No event tells that they came: `person` says where they are.
  `repair` puts a broken part up again as work, `building`, `wall` and
  `fit_opening` have something new put up as work, never at once, and
  `call_off` ends an order for work. `works` has each by its site. `gate` and
  `road` shut a gate or a road with false and open it with true. People on the
  way go round as they do for the player, and with somebody in the gateway it
  is refused.
  `group` gives several people one order, `"go"` with a place, `"hold"` or
  `"stand_down"`, and answers with those who cannot follow it and why. With
  none it is taken. Otherwise nobody moves, the player is told, and the script
  goes on and may order the others. This, and an order for work that no longer
  fits in the tick, are the only refusals that do not drop the rest that was
  ordered on the same event. The people are a list of at most 64 ids. One with a gap in it, as from filtering a roster by its index, or
  with anything else in it is refused whole, and drops the rest as well. Once
  an order was refused that way, later ones on that event are not tried, and
  `group` answers with nobody. While a rule thinks, the clock stands and the view goes
  on; from half a second the clock says so. What the player orders meanwhile
  comes after the rule's orders, so it wins. A notice says whom a script took
  off, sent or put back, and their card says who told them. The custody list
  (**F4**, then **F7**) and `custody_trace` name the script and the event
  behind each order; the player's have no `by`.
- **When a script stops,** or is edited, nobody it took off goes back by
  themselves. The next rule can put them back, as the shipped scripts do:
  whoever is `off` and not `told_by` the player. A notice names each with a
  button to their card, until they are back at work or the player sends them on.

```sh
STRATEGY_DRIVE_HZ=4 target/release/strategy-engine --drive < tests/traces/live-rules.jsonl > target/live-rules.jsonl
jq -c '[.traffic.tick, .script.running.name, .script.orders, .script.failed.reason, .script.refused.reason]' target/live-rules.jsonl | uniq
```

This trace applies `keep_stocked` and finds its order in the custody list,
then a script with a type error, which is refused, then one that never ends.

[`lookout.luau`](../assets/scripts/lookout.luau) uses the time, the people and
the ways. `tests/traces/live-lookout.jsonl` applies it: a carrier leaves the job
at 13:00, stands on the far bank and goes back to work at 16:00. Then a wall
with a shut gate closes the bridgehead off and the hours are edited, and the
next lookout finds no way and stands by the bakery. A save and a load give
nobody an order twice.

`tests/traces/live-told-only.jsonl` shows who knows what. Strangers stand in
the hollow, and a script that asks for one of them stops as for an id that never
was. Another asks for them on every tick: the scout sees them and nothing
happens, the scout is home and it sends somebody to where they were seen, while
its voice for the strangers has long taken them to the palisade.

```sh
STRATEGY_DRIVE_HZ=10 target/release/strategy-engine --drive < tests/traces/live-told-only.jsonl > target/live-told-only.jsonl
jq -c '[.script.failed.reason, (.script.orders // [] | map([.tick, .by.voice, .order.op, .order.resident, .order.to]) | last)]' target/live-told-only.jsonl | uniq
```

`tests/traces/live-strike-at-sight.jsonl` has a voice fight people it does not
know. Three villagers hold at the gate, and the strangers go to where the gate
is in sight and strike any villager they see: the first is a carrier in the
street. The voice hears that somebody fell and takes its people back. Then one
more stranger strikes at sight by the gate, and a second script stops at its
first blow and says all it can find out about whom it hit, which is nothing but
the outcome:

```sh
STRATEGY_DRIVE_HZ=10 target/release/strategy-engine --drive < tests/traces/live-strike-at-sight.jsonl > target/live-strike-at-sight.jsonl
```

[`stand-to.luau`](../assets/scripts/stand-to.luau) uses the reports.
`tests/traces/live-reports.jsonl` applies it: a scout comes home and tells of
three strangers, and two carriers leave their work for the gate until the news
is two hours old. While it is younger they also go in a delivery that begins
later. It puts back whomever a script took off, wherever they stand, also after
an edit, and leaves alone whomever the player told last in this delivery, at
work or off it. An order to strike counts as telling. Whoever has fallen is
skipped: they follow no order, and one refused order drops all that were given
with it. The trace loads and plays it again with a gate closed on the
scout's way, and a third time without the script.

```sh
STRATEGY_DRIVE_HZ=10 target/release/strategy-engine --drive < tests/traces/live-reports.jsonl > target/live-reports.jsonl
jq -c 'select(.script.orders) | .script.orders[] | [.tick, .order.op, .order.resident, .by.on.sighting.by]' target/live-reports.jsonl | uniq
```

[`gatekeeper.luau`](../assets/scripts/gatekeeper.luau) uses the work and the
gates. `tests/traces/live-gatekeeper.jsonl` applies it: a panel of the palisade
breaks and the script orders it up again, a scout tells of a stranger and it
shuts the gate until the news is two hours old. The player opens it and it
stays open; they undo that, and the script opens it in time. The trace then loads and plays
`keep_stocked` beside a repair, which it leaves alone, tries two orders that
cannot be followed, and breaks the panel once more without a script, where
nothing is ordered.

```sh
STRATEGY_DRIVE_HZ=10 target/release/strategy-engine --drive < tests/traces/live-gatekeeper.jsonl > target/live-gatekeeper.jsonl
jq -c 'select(.script.orders) | .script.orders[] | [.tick, .order, .by.script]' target/live-gatekeeper.jsonl | uniq
```

[`stand-in.luau`](../assets/scripts/stand-in.luau) uses the places.
`tests/traces/live-stand-in.jsonl` applies it: a stranger fells the baker, the
script gives the bakery to somebody without work, and the same batch goes on.
Without a script it stays empty. `tests/traces/live-script-build.jsonl` has a
script of its own order a piece of wall and a workshop as work. The workshop joins
the delivery that runs and is staffed, and a gate is fitted into the palisade. A place
that is taken and a building in the river are refused, and nothing changes.

```sh
STRATEGY_DRIVE_HZ=10 target/release/strategy-engine --drive < tests/traces/live-stand-in.jsonl > target/live-stand-in.jsonl
jq -c 'select(.script.orders) | .script.orders[] | [.tick, .order, .by.script]' target/live-stand-in.jsonl | uniq
```

[`muster.luau`](../assets/scripts/muster.luau) and
[`breach.luau`](../assets/scripts/breach.luau) use the blows and the groups.
`tests/traces/live-raid.jsonl` applies the first: a scout tells of strangers,
and three people leave their work and hold by the gate by one order. The second
then has the strangers strike a panel of the palisade and pass where it stood,
on the blow that broke it. The trace loads and tries an order that cannot be
followed, and plays it a last time without a script, where nobody moves.

```sh
STRATEGY_DRIVE_HZ=10 target/release/strategy-engine --drive < tests/traces/live-raid.jsonl > target/live-raid.jsonl
jq -c 'select(.script.orders) | .script.orders[] | [.tick, .by.script, (.by.on|keys[0]), .order.op, .order.people]' target/live-raid.jsonl | uniq
```

[`siege-day.luau`](../assets/scripts/siege-day.luau) runs a whole day: meals, the
levy, the watch gate, the raid and the repair. `tests/traces/live-day.jsonl`
plays it from a scout's report to the mended palisade at the next dawn, saves
while the repair runs, applies another rule and loads the save. The player puts
the raiders on the ground, sends the scout, takes the miller off work and back
and adds one fuel; the script does the rest. The raiders are a voice of their
own there: it knows nobody of the levy, sends them to the far side of the gate
and has them strike whom they see. Play it at 4 Hz, which takes about
half a minute.

In `--drive` each frame waits for the script too. After
`{"op":"window_pace","on":true}` a frame waits no longer than a window's does. With `"frames":20` as well, the clock stands for 20 frames whenever a
script hears news, on any machine. `tests/traces/live-thinking.jsonl` goes through a hold that way:
`script.hearing_ms` and `wait_for` with `hearing` and `heard` show it.

Before it is applied, a script is asked once for every crew on the jobs on
offer and told of one arrival for each request, of two blows, of one report and of one tick,
so `return 0` is refused there. No way is searched for in that trial, nobody
has told of anything and nobody sees anything. One that fails later hands that same decision or event to the last rule
that worked, and play goes on. The viewer says so once, the panel keeps the
reason until the next Apply or delivery, and `script.failed` holds the name,
tick, reason and what it failed at. An order that the engine refuses is no
failure: the script stays, and a notice and the panel say what it ordered and
why not. `script.order_refused` has each such order and its reason in `tried`.

A save holds the script in force and the rule before it, and a load puts them
back (`tests/traces/live-rule-save.jsonl`). If the load refuses a script, the
built-in rule takes its place and `script.unfit` holds its text and the reason.

## Apply a local dispatch draft

A resident scene can also follow a script file. Use a copy so edits don't
change the [reference rule](../tests/dispatch/working-street.luau).

```sh
cargo build --locked --target-dir target/draft
draft=$(mktemp -d)
head -5 tests/dispatch/working-street.jsonl > "$draft/street.jsonl"
cp tests/dispatch/working-street.luau "$draft/street.luau"
echo "$draft"
target/draft/debug/strategy-engine --apply-dispatch "$draft/street.luau"
```

The engine checks the script, runs the adjacent `street.jsonl` to tick 360
and waits for stdin. In another editor replace the printed directory's
`street.luau` with [`one-carrier.luau`](../assets/scripts/one-carrier.luau).
Nothing watches the file. Send these lines to the running process:

```jsonl
{"op":"apply_dispatch"}
{"op":"step","ticks":1868}
```

Check that the two loads in flight arrive and only one carrier takes the
next trip. With that build, `--viewer` and `--drive` also accept the
`.luau` path. **Apply dispatch** pauses playback. A rejected edit reports
why and keeps the previous rule; a successful edit switches between ticks.

A draft is a [rules module](#write-a-rules-module) with only the `load`
handler: a resident scene has no command log for a script's orders. Stay
within available stock, unclaimed demand and crew capacity.

**Only when upgrading Luau:** the [checker version test](../tests/luau_binding.rs)
relies on a source check. Compare `VM`, `Compiler`, `Ast`, `Bytecode`,
`Common` and `Config` in both crates' bundled `luau/` trees (`luau0-src` and
`luck_type_checker`), plus the checker's `Analysis`, against the matching
[upstream release](https://github.com/luau-lang/luau/tree/3d91c9d5c280c95bfc4be63aac46012cf861d394)
(currently 0.748) before updating the version assertions.

## Requirements for later features

Every new player or editor action needs a typed engine command and an
observable result. The viewer UI and the offscreen driver (`--drive`) call
the same handler, so an agent can exercise any control a player can click.
No hidden agent-only rule changes.

Keep verification lean and aligned with [AGENTS.md](../AGENTS.md): add 1–3 high-signal tests per feature in existing test targets covering core behavior, key invariants, and the primary failure path. Do not add fuzzing/adversarial CLI-parser tests, exact error-wording pins, mutation-test pins, or standalone `test/*` follow-up PRs.

| Area | First experiment and evidence |
| --- | --- |
| Simulation and liveness | Add explicit seeds before introducing randomness. Check arrival within a bound or a reported obstruction, not just absence of crashes. |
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
