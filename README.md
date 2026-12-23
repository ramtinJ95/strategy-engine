# Strategy Engine

A custom Rust engine for a colony survival and strategy game. The player
places buildings and major roads freely. The engine fits connecting paths
and can generate an editable village or town from a seed.

Start with the [engine roadmap](docs/roadmap.md) for what works now,
what to build next and how we'll decide when to start the game.

See the [game design](docs/design.md) for how the town you build by day
shapes the battles you fight at night. The [engine direction](docs/engine-direction.md)
records the technical targets, visual references and open questions for
world generation and authoring. Use the [concepts reference](docs/concepts.md)
to choose a question and a comparison when working on a specific system.

## Play the river valley

Building needs Rust, and clang (`clang++`, on Windows `clang-cl`) for the
checker of the game's scripts. On Linux it also needs ALSA: its headers and
`pkg-config` to build, and `libasound` to start, also for `--drive`. A build with
`--no-default-features`, which has no viewer, needs neither.

```sh
cargo build --release --locked
target/release/strategy-engine --viewer
```

The first launch of each build prepares the [river](scenes/river.jsonl)
in the user cache. Damaged packages rebuild automatically.
Six carriers start the grain → flour → bread run. The top strip shows
store stock, time of day and the compass. Click the clock for the time, light, air and sound,
**Pause** (Space or P) to stop, **Step** (N) for one tick, or **Home** to
return to the settlement. At a shortage, open **Orders** to add fuel and
resume play. **Scenario** holds the full order controls.
Pick **House** and hover over the grass beyond either end of the road.
A stone base and steps fit gentle slopes. Press **R** to turn the door
and click to build. Drag an idle building to move it. Click a building
for **Refit**, or a road to close it. **Draw road** follows the pointer;
**Backspace** removes a point. Double-click or press **Enter** to finish.
Click **Undo** or press **Cmd+Z** (elsewhere **Ctrl+Z**) to reverse an edit without rewinding
the delivery. **Esc** or right-click cancels a tool, then clears the selection.
[Replay these edits](docs/testing.md#preview-a-building-edit).
**Overlays** shows terrain fields, **View** (F8) holds graphics and gates,
and **F4** shows the region grid, timings and valley inputs.
**View → Terrace** switches to the market road editor. **Live valley** returns
to the same delivery, edits and camera. Only the active scene advances.
Closing the viewer ends this unsaved session.

## Shape a mountain pass

```sh
cargo run --release --locked -- --viewer scenes/highlands.jsonl
```

![Two ridges around a road through a wooded pass](scenes/highlands.jpg)

Choose **Frame terrain → Reroll ridges** to change the slopes under the
same trees and boulders. Adjust **Peak** or widen the flat pass. The
renderer, picker and collision probes use [the same terrain surface](docs/testing.md#inspect-a-generated-pass).

For a larger landscape, open `--viewer scenes/range.jsonl`. **Frame terrain**
shows the 384 m square. Press **F4** and zoom in on a distant ridge to
see how much of the mesh the camera and shadows still need.

To [survey a 3.072 km square](docs/testing.md#cross-three-kilometres)
without keeping the whole map in memory, bake it once and open the package:

```sh
dir=$(mktemp -d)
target/release/strategy-engine --bake-regions scenes/long-range.jsonl "$dir/map.sqlite"
target/release/strategy-engine --viewer "$dir/map.sqlite"
```

Open **Map** and click a ridge to jump there. Pan with **WASD**, orbit with **Q/E**
and press **F4** to watch regions load. **Home** returns to the pass.
This view shows
[saved changes](docs/testing.md#stream-a-mountain-pass-and-revisit-a-save)
but does not edit the map. To [play a streamed grain delivery](docs/testing.md#play-a-streamed-delivery),
bake `scenes/river.jsonl` with `--bake-regions --navigation` and open the
package in the same viewer.

## Generate a village

```sh
cargo run --release --locked -- --viewer scenes/village.jsonl
```

![Walkers climbing through a generated hillside village](scenes/village.jpg)

Start with **To mill → Send 50 → P**. Watch the line turn onto the stairs.
Pick a tree in the scene to change its species or drag it to another plot.
**Vary asset** rebuilds just the selected tree, boulder or building.

Try **Next** or open **Map settings** to stage a different seed, landscape
or number of homes, trees and rocks. **Replace map** discards current edits
and builds the new village. **Reset layout** restores the file as opened.
Use **Copy map JSON** before replacing a layout you want to keep.
[Generate, save and replay without a window](docs/testing.md#generate-an-editable-village).

### Where should the mills go?

Open `--viewer scenes/town.jsonl`, choose **Frame sites**, then press **P**.
The engine builds 16 connected wards and assigns 8,192 individual
orders. With a mill in each ward, 828 jobs finish in the first minute.
Sending everyone to four shared mills cuts that to 208, even though
more people are on the road. [Replay both layouts](docs/testing.md#compare-local-and-shared-mills).

![Generated town with local mill traffic at tick 3,600](scenes/town.jpg)

### Can the delivery fit through the door?

On the original village, try **To mill → Haul 12 → P**. The walkers
fit on their own, but the red packs need more room. All 12 carriers
queue outside the mill and no delivery is credited.

Click **Clear**, select **mill** and increase **Depth** from 4 to 5 m.
This widens its west entrance. Select **bakery** and repeat the trial:
[all 12 deliveries now arrive](docs/testing.md#haul-crates-through-a-tight-entrance).

## Try the placement sandbox

Launch the native viewer with the [courtyard map](scenes/courtyard.json):

```sh
cargo run --release --locked -- --viewer scenes/courtyard.json
```

![Building sliders and the generated road around the fountain](scenes/viewer.jpg)

The map contains no road points. Move the fountain clear of the line
between the bakery and mill. The road should straighten while you drag.
Select **store** and uncheck **Disconnect from roads** to see how the
network changes. Resize a building or adjust its walls and roof. Use
**Copy map JSON** to keep your edits in a new `.json` file. Only authored
choices are copied, not the generated bends.

### Walk from the bakery to the mill

In the courtyard, **Reset layout**, select **bakery**, click **To mill**
and press **P**. The walker leaves the bakery and rounds the fountain
on the generated road. Keep the camera still and the roofs on. Once the
sidebar reports **Arrived**, move the fountain clear of the route and
repeat. The straight walk takes 570 ticks instead of 649. Close the mill
door and run it again: the walker stops at the door.

![The test walker following the generated bend past the fountain](scenes/crossing.jpg)

### Watch 50 walkers queue at the bends

Open `--viewer scenes/highroad.json`. Select **bakery**, choose **To mill**,
then **Send 50** and **P**. Watch the line compress on the approach to each
turn and spread out again. The first walker arrives at tick 2,610, the last
at 4,619. [Replay the traffic trial](docs/testing.md#queue-a-group) or
[inspect frame counters](docs/testing.md#read-frame-and-renderer-counters).

![A queue of 50 walkers taking the switchback](scenes/highroad.jpg)

For a capacity test, open `--viewer scenes/avenues.jsonl`, choose
**Frame sites** and press **P**. Watch 8,192 walkers depart on 64
independent streets. **Home** zooms back in without pausing anyone.

### See when work actually finishes

Open `--viewer scenes/shift.jsonl` and press **P**. Twelve people take
the stairs to the mill. At tick 1,800 everyone is inside but eight are
still working. The last job finishes at 2,337.
[Inspect a resident's order](docs/testing.md#follow-individual-work-orders).

In `--viewer scenes/shuttle.jsonl`, four carriers make three deliveries
each. Press **P** and watch the red packs go up the stairs and the same
people come back empty. [Trace the return trips](docs/testing.md#make-the-return-trip).

### Run out of timber

Open `--viewer scenes/supply.jsonl` and press **P**. The store wants two
loads of timber but the mill has only one. Watch the same crew switch
to grain for the bakery. When everyone is home, select the timber request,
click **Restock +1** and press **P**. The outstanding delivery resumes.
[Inspect the stock ledger or carry it into another run](docs/testing.md#dispatch-from-finite-stock).

Now try `--viewer scenes/crossing.jsonl`. Grain goes downhill and bread
goes uphill on the same stairs. Watch convoy 1 wait at the bakery for
convoy 2 before heading home. [Compare with an unregulated crossing](docs/testing.md#share-a-single-file-road).

### Follow grain from the store to the oven

Play `--viewer scenes/production.jsonl`. Grain goes to the mill, flour
down the steps to the bakery and bread back to the store. Only half the
bread arrives. The bakery still has flour: **Add 1 fuel at bakery** and
press **P** to bake and deliver the second batch.
[Trace each transfer and batch](docs/testing.md#run-a-production-chain).

### Divert a loaded convoy

Open `--viewer scenes/diversion.jsonl`. Before pressing **P**, click
**Hold convoy** and **Avoid bridge**. The cyan route takes the long way
around the well instead of the gold shortcut. Choose **Release convoy**
and press **P**. [Replay the decision at the fork](docs/testing.md#divert-a-loaded-convoy).

![Four loaded carriers waiting before the turn to a 35 m detour](scenes/diversion.jpg)

### Compare an edit without waiting for a walk

Select **bakery**, choose **To mill**, then press **T** to pin the trip.
Drag the fountain north. Gold shows the previous route, cyan the new one.
In this layout the shortcut saves 1.32 seconds. Close the mill door and
the route stops at a red cross instead of showing an arrival time.
Press **T** again to unpin. Agents can [forecast the same trip](docs/testing.md#compare-two-door-to-door-routes).

![The original bend and the new straight road with travel times](scenes/compare.jpg)

### Climb to the upper road

Open `--viewer scenes/hillside.json`. With **bakery** selected, click
**To mill** and press **P**. Both roads end at the same flight of steps.
The walker has to go around the fountain and climb 2.88 m to reach the
mill. Rotate the bakery with **R** and repeat: the new south-facing
door adds 115 ticks to the same delivery route.

![The walker partway up the only route to the high ground](scenes/hillside.jpg)

To compare crossings, reset the layout, pin the bakery-to-mill trip
with **T**, then drag a tread east along the wall. Moving the stairs
7 m towards the mill **adds 2.25 seconds** to the whole trip. The
bakery now has a longer approach. Dragging into the fountain's
setback is rejected; **Esc** cancels a move.

Look for the bakery's red twin stacks, the mill's canvas sails and the
store's green roof lantern. Select a building and scroll to **Roof landmark**
in the inspector to swap the kit. **R** rotates the kit with the entrance.
These are static architectural parts, not production or wind simulation.

### Compare a hand-drawn road

Launch with `--viewer` and choose **View → Terrace** for the
[market road scene](scenes/terrace.jsonl). This road is hand-drawn.
The bakery path bends around the fountain, but dragging the fountain
onto the road is rejected rather than moving the road.

| Action | Control |
| --- | --- |
| Select or move a site | Left click or drag |
| Move a terrace crossing | Drag the stairs along the wall |
| Rotate selected building clockwise | R |
| Lift or lower the selected roof | L |
| Play or pause a walk | P |
| Pin or unpin a building-to-building trip | T |
| Pause and advance one tick | N |
| Show [frame and renderer counters](docs/testing.md#read-frame-and-renderer-counters) | F4 |
| Show [time, light and air](docs/testing.md#set-resident-time) | F6 |
| Cancel a move | Esc |
| Pan | WASD or right drag |
| Orbit | Q / E or middle drag |
| Zoom around the pointer | Scroll or pinch |
| Return to the starting camera | Home |

With **F4** open, compare the still view, a walk and a site drag. A cached
view needs no settlement draws. Walking updates a small separate vertex
buffer. Dragging updates nearby [site buffers](docs/testing.md#read-frame-and-renderer-counters)
and recalculates paths, without re-uploading unchanged terrain. The memory
estimate covers renderer resources, not total VRAM.

On the town map, choose **Frame sites** and zoom back into one street.
**Last mesh** compares how much [static geometry](docs/testing.md#read-frame-and-renderer-counters)
the camera and shadow passes submit. An offscreen roof can still shade the road.

Use the site list and **Focus** to find a hidden building. **Reset layout**
restores the scene you opened. The viewer never overwrites your file.
Open a [JSON map](docs/testing.md#author-a-map) or
[replay JSON Lines](docs/testing.md#replay-a-layout-in-the-viewer).

<details>
<summary>Optional building diagnostics: cutaways, shadows and rain</summary>

```sh
cargo run --release --locked -- --viewer scenes/workshop.json
```

Click **Frame room**, then press **L**. Watch the roof shadow on the
grass: it should stay put. Drag **Hinge** from 90° to 0° and watch the
sunlight disappear from the floor. Press **L** again to replace the roof.

![Same workshop with and without its roof visible; the shadow stays put](scenes/workshop.jpg)

The room is always there. The camera can skip the roof, gables and upper
chimney without removing them from the sun's view. The hinged door, by
contrast, moves in both views. [Reproduce the comparison without a window](docs/testing.md#compare-a-cutaway-with-a-physical-edit).

### Can rain get in before you can?

In the workshop, enable **Doorway probe** and leave it at 0.60 m wide and 1.80 m tall.
Try the **Hinge** slider at three angles:

| Door | Straight entry | Vertical rain | Rain driven into the doorway |
| --- | --- | --- | --- |
| 0° | Blocked | Roof | Door |
| 70° | Blocked | Roof | Exposed |
| 90° | Clear | Roof | Exposed |

The wireframe shows the body at first contact or at the end of the test.
The blue dot marks the rain sample just inside. These markers show through
walls. Press **L**: lifting the roof should never change the readings.
Raise the probe height to 2.20 m and check the lintel with the door wide open.
[Replay the physical checks without a window](docs/testing.md#test-passage-and-rain-cover).

These are geometric queries, not simulated weather.
The prototype has one storey, direct shadows and ambient fill. It does
not yet simulate collision response, wetness, structural support or bounced light.

</details>

## Follow a path one tick at a time

The [walk trace](scenes/walk.jsonl) sends a test body along the bakery path
at 2 m/s, stopping the clock beside the fountain.

```sh
cargo run --release --locked -- --viewer scenes/walk.jsonl
```

Select **bakery** in the sidebar and press **P** to continue. Pause
near the turn and tap **N** to advance one tick at a time.
Use **From road** to restart at the road or **Door** to test just the last
two metres. Both start paused with the current probe dimensions.
**Clear** removes the walker and restores the probe overlay if enabled.

To run the same walk without a window:

```sh
cargo build --locked
{ cat scenes/walk.jsonl; echo '{"op":"step","ticks":600}'; } |
  target/debug/strategy-engine | jq 'select(.result=="motion") | {tick,status,position}'
```

Expect arrival inside at tick 415. Change the bakery hinge to 70° in the
input and repeat: the path stays put but the body hits the door.
[Movement commands and limits](docs/testing.md#replay-a-walk).

## Run without a window

The [diagnostic plan](scenes/terrace.svg), layout edits and picking run
without a graphics adapter. Add `--no-default-features` to the Cargo build
to omit the desktop viewer entirely.

```sh
cargo build --locked
target/debug/strategy-engine --schema
target/debug/strategy-engine < scenes/terrace.jsonl
cargo test --locked
```

For a fixed morning view, send `{"op":"set_time","minute":600}` before
`capture`. The [saved time](docs/testing.md#set-resident-time) does not
advance or restart the trial. Omit it for noon.

For an experiment, move the fountain in the same session and ask for a
second snapshot. The bakery path should straighten. The mill should not move.

```sh
{
  cat scenes/terrace.jsonl
  echo '{"op":"site","id":"fountain","center":[0,2],"size":[4,4]}'
  echo '{"op":"inspect"}'
} | target/debug/strategy-engine | jq 'select(.result == "snapshot") | .paths'
```

## Test the viewer without opening a window

The [settlement review](tests/traces/settlement.jsonl) walks the same
route before and after dragging the fountain aside. It checks both the
visible change and the time saved. Run the viewer tests on a graphics host:

```sh
cargo test --locked --test agents drive:: -- --include-ignored
```

The tests inspect the resulting state **and** pixels, including the sidebar
and profiler. Each process has its own clock, input and rendering target.
Use `--drive --compact scenes/town.jsonl` for traffic totals instead of
8,192 individual records. Send `{"op":"inspect"}` for a full frame at the same tick.
See [how to drive the viewer](docs/testing.md#drive-the-viewer-without-a-window)
to replay the trace or branch an experiment.

## Capture the same layout in 3D

After building, run this from the repository root with `jq` and `base64`:

```sh
{ cat scenes/terrace.jsonl; echo '{"op":"capture"}'; } |
  target/debug/strategy-engine |
  jq -er 'select(.result == "capture") | .png_base64' |
  base64 -d > target/terrace.png
```

Open `target/terrace.png`. To look back from the other side, replace the
last JSON command with `{"op":"capture","camera":{"yaw":158,"span":48}}`.
The engine fits a timber-framed building to each site with a door.
Sites without doors can be oaks, firs, boulders or a default stone basin.
Footprints are axis-aligned. Rigid plots stand on level ground; props
can sit on slopes. A map can have [seeded hills](docs/testing.md#inspect-a-generated-pass)
or [one raised terrace](docs/testing.md#cross-a-terrace). Movement trials
can run one walker or a group, not a persistent population.

See [agent control and quality checks](docs/testing.md) for the protocol,
parallel sessions and how new features should be tested.

## Target stack

| Layer | Technology |
| --- | --- |
| Language | Rust, 2024 edition |
| Graphics | wgpu and WGSL shaders |
| Rendering | Custom 3D renderer |
| Physics and simulation | Custom Rust |
| World editor | egui |
| Windowing | winit via eframe |
| Audio | Samples made in code, played through cpal |
| Math | glam |
| World definitions | JSON and Serde |
| Regional saves | SQLite (door angles and prop overrides) |
| Animation references | CMU Motion Capture Library |
| Build and tests | Cargo |

The viewer and headless captures use the same wgpu 30 drawing code.
The viewer displays the GPU texture directly rather than encoding a PNG per frame.

## Working camera direction

View a 3D world from above at an angle. Let the player pan, rotate and zoom.
As the camera zooms out, tilt it toward a more overhead view so the player
can read the settlement layout. Keep the horizon out of frame.

## Visual direction and procedural construction

Aim for a painterly medieval miniature in full 3D. Use distinct roof shapes,
warm timber, textured stone and patches of vegetation to make streets and
buildings readable from above.

Build a small kit of authored parts and let the engine fit them to the site.
For example, a house can assemble wall bays, doors and roof sections to suit
its footprint. The doorway marks where a path can meet the house. The path
should skirt solid foundations, widen at junctions and blend into the grass.
At a change in elevation, a stair landing can serve as another connection.

Keep the walkable route and the visible surface in agreement. A villager
should be able to follow the path the player sees, including on stairs.

See the [hillside replay](tests/traces/hillside.jsonl) for the first
working example.
