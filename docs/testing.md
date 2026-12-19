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
Use `--schema` for the command shapes. Coordinates are metres on the ground
plane `[x,z]`, east and south positive. IDs use 1–64 ASCII letters, numbers,
underscores or hyphens. Edits replace an object of the same kind and ID in full.

| Operation | Effect |
| --- | --- |
| `road` | Set a 2 m wide road through two or more points. Each segment must be at least 1 cm long. |
| `site` | Set center, size and optional midpoint door (north/east/south/west). Omit the door for an obstacle. |
| `remove` | Remove a known ID. |
| `reset` | Clear this world. |
| `inspect` | Return roads, sites and path points by site ID in a snapshot. A door with no route has a null path. |
| `preview` | Return a diagnostic SVG of that same layout. A disconnected door is marked red. |

Centers and road points are limited to ±10,000 m, site dimensions to 1–10,000 m.
Sites reserve 0.75 m on each side for 1 m wide footpaths. Roads cannot cross
a site's footprint expanded by 1 m. These are prototype constraints.

Edits return `{"result":"applied"}` or `{"result":"error","error":"..."}`.
A rejected edit leaves the previous layout intact. The stream stays usable
but exits nonzero at EOF if any command failed. Treat a missing reply or an
unexpected exit as a failure. A client should bound waits and retain the failing
input rather than retry silently.

## What we verify now

- Run `cargo test --locked`. The process tests launch four live engine sessions,
  compare identical runs byte for byte, and remove a road in only two of them.
  This tests isolation and replay on the same build, not cross-platform float
  determinism or simultaneous writes to a shared world.
- Placement tests exercise all four door orientations and 25 obstacle positions
  per orientation. They check actual routes exist before sampling clearance.
- Compare the SVG to [the reviewed plan](../scenes/terrace.svg). To inspect a
  proposed change, run the command below and open the result before updating
  the reference. This checks vector output, not GPU pixels.

```sh
target/debug/strategy-engine < scenes/terrace.jsonl | jq -r 'select(.result == "preview").svg' > target/terrace.svg
```

Routing currently recomputes on observation. It tests lines of sight between
padded corners and projected points on roads, then finds detours back from
the roads. Checking every corner pair against every footprint can cost cubic
time. Use this for small layouts, not a city-scale performance claim.

## Requirements for later features

Every new player or editor action needs a typed engine command, an observable
result and a replayable example. The future UI and agent driver should call the
same handlers. A direct command tests the rule; a separate raw-input test must
cover picking, focus and mapping to that command. No hidden agent-only rule
changes. A shared-world test would need one ordered command stream with
explicit conflict handling; isolated trials do not require multiplayer netcode.

| Area | First experiment and evidence |
| --- | --- |
| Simulation and liveness | Add explicit seeds and fixed-tick stepping before autonomous movement. Pause, step, save and replay a route. Check arrival within a bound or a reported obstruction, not just absence of crashes. Fuzz edits and save minimal failing traces. |
| Game feel and responsiveness | Drag a road through a tight gap. Show a responsive preview, explain invalid placement and preserve player intent. Measure input-to-preview delay. Compare camera damping and acceleration on identical pans and zooms. |
| Interface and accessibility | Place a building by mouse and controller. Verify focus, remapping, text at settlement zoom, non-colour error cues and reduced motion. Check longer translated labels. |
| Geometry, nature and materials | Move and rotate a house next to stairs. Check doorway alignment, slope limits, seams, ground blending, repeated textures and vegetation obstructing paths. Verify that a walker uses the visible surface. |
| Lighting, shadows, water and camera | Capture the same bridge, road and gate at noon, dusk and night. Compare silhouette, shadow leaks, reflections and exposure with the art reference. Record moving shots for flicker and ghosting. |
| Audio and animation | Record foot contacts and surface sounds on stairs. Check that alerts remain distinct over crowds, with redundant visible cues. Review timing and perceived weight by ear and eye. |
| Performance | Record build, device, resolution, scene size and warmup. Track CPU/GPU timings, p50/p99 frame times, hitches and memory separately. Benchmark alone, not beside parallel tests. Pick budgets on target hardware before enforcing gates. |
| Fun and player agency | Have a person lay out a settlement without instructions. Can they predict where a path will go, understand a rejection and choose a different layout? Compare alternatives in blind playtests. Agent completion does not establish fun. |

Use the design vocabulary to choose experiments, not as a requirement to
implement every technique. For example, test readable night combat before
choosing a GI method, and measure a real bottleneck before adopting meshlets.
Platformer jump mechanics and network prediction need a gameplay reason first.
