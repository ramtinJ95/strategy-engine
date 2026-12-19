# Strategy Engine

A custom Rust engine for a colony survival and strategy game. The player
places buildings and major roads freely. The engine fits connecting paths
and, eventually, local details to those choices.

See the [game design](docs/design.md) for how the town you build by day
shapes the battles you fight at night. Use the [concepts reference](docs/concepts.md)
to choose a question and a comparison when working on a specific system.

## Try the placement sandbox

The first prototype runs without a window or GPU. The bakery path detours
around the fountain; the mill has a clear route to the market road.

![Diagnostic plan of the market road, bakery, fountain and mill](scenes/terrace.svg)

```sh
cargo build --locked
target/debug/strategy-engine --schema
target/debug/strategy-engine < scenes/terrace.jsonl
cargo test --locked
```

For an experiment, move the fountain in the same session and ask for a
second snapshot. The bakery path should straighten. The mill should not move.

```sh
{
  cat scenes/terrace.jsonl
  echo '{"op":"site","id":"fountain","center":[0,2],"size":[4,4]}'
  echo '{"op":"inspect"}'
} | target/debug/strategy-engine | jq 'select(.result == "snapshot") | .paths'
```

This is a flat layout test, not the 3D renderer. Footprints are currently
axis-aligned rectangles, major roads are polylines, and generated footpaths
are independent. No terrain, pedestrian simulation or decoration yet.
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
| Windowing | winit |
| Controllers | gilrs |
| Audio | Kira |
| Math | glam |
| World definitions | JSON and Serde |
| Save games | SQLite |
| Animation references | CMU Motion Capture Library |
| Build and tests | Cargo |

Use the egui integrations to choose compatible graphics and windowing versions.
For egui 0.38.1, egui-wgpu targets wgpu 30 and egui-winit targets winit 0.30.13.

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

## Next 3D experiment

Load a small JSON scene with two houses, a fountain and a stairway up a
terrace. Connect the doors to the stairs around the fountain. Move or rotate
one house in the editor and check that its path meets the new doorstep
without cutting through either building. Send a villager along the route.
Inspect the joins from street and settlement zoom levels as the camera rotates.
