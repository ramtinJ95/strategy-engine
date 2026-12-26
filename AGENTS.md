# Working on the engine

## Priorities

- Start with the [game roadmap](docs/game-roadmap.md). **Milestone A (Playable Riverside Valley)** passed on 26 December 2026 and game development has started. Work on the **current game slice** and run it to its exit check. The [engine roadmap](docs/roadmap.md) records what the valley already does. Do not spend work on **Milestone B** (generated caves, 16k-resident stress certification, crash-recovery/regrowth hardening, hardware VRAM certification) unless explicitly asked.
- Read [the game direction](docs/design.md) and [engine targets](docs/engine-direction.md). Every PR should visibly or functionally move us closer to playing *A siege on the river*.
- **The game drives the engine.** A Rust change must be a mechanism that the current game slice names. Do not start engine work that no slice asks for. The rules of the game (who musters, what a meal costs, when raiders come, what counts as lost) live in strict Luau and in data under `assets/`, never in Rust.
- **One or two features at a time, picked by the owner.** Run each to its roadmap exit check before starting another. Do not open a new feature, or spread work across more roadmap items, without the owner's pick.
- **The default valley is the target.** The default viewer (`--viewer` with no file) opens the streamed Live valley. A feature is done only when it works there, on the streamed landscape, composed with everything else in it. The Terrace, the resident viewer, named scenes and `--*-fixture` flags do not count as delivery; do not add new fixture flags.
- **Build physics and building blocks, never mechanics hardcoded per thing.** This applies to every PR. A feature belongs in a general system (physical rules, materials, flow, structure, navigation, parts that compose), and each building, good, unit, road or scene is data that uses it. Do not write a code path that only works for one named thing. If a change only handles the case it was written for, generalise it before opening the PR.
- **Readability first, finish later.** Start at settlement zoom with roofs on. A new mechanism must read there without labels: who is who, what changed, which route is affected and where to step in. Keep the viewer controls responsive. Stand-in looks are enough until the siege day runs, so a second kind of actor can be a recoloured villager. Do not spend work on the roadmap's **Finish** items (painted atlases, HDR, falls and foam, the gorge, planting tools, rain sound) unless a stand-in hides something the player must read, or the owner asks. Treat interiors and cutaways as secondary unless a specific strategy decision needs them.
- **Every control is a typed command.** Each new player or editor action gets a typed engine command with an observable result. The viewer UI and the offscreen driver (`--drive`) call the same handler, so agents can exercise anything a player can click. No hidden agent-only rules.
- Work on feature branches and open pull requests. Never push to `main`.

## Workflow discipline

- **Show the default valley change in every feature PR.** Attach before and after stills of the default valley from the same fixed camera. If the picture does not change, name the game capability the PR adds and show it used in the default valley (a `--drive` trace and its result). A PR that can do neither is not a game slice; question it before starting it.
- **Inspect what you render.** When a change is visual or interactive, exercise real controls in the offscreen viewer (`--drive`), assert the main outcome, and visually inspect captures from the changed build before opening a PR.
- **One review round, on real defects.** Block only on a bug or broken visual that a player can reach in the default valley, or a break of a Priorities rule. Fix those in the PR before merging. Everything else found in review becomes a GitHub Issue, not a second round. Never dump mutation-test survivor lists, 1-ULP float checks, or error-wording nitpicks into PR reviews or `docs/roadmap.md`.
- **Fast local verification:** Run `cargo fmt --check`, `cargo clippy --locked --lib --bins --tests -- -D warnings`, and `cargo test --locked` (use `cargo test --locked --lib <filter>` while iterating to avoid relinking integration binaries, plus targeted ignored capture tests when changing rendering/viewer code). Also run `cargo check --locked --no-default-features` so the headless build keeps compiling. Do not run release sweeps, `--no-default-features` tests, or multi-km stress suites unless you changed those specific subsystems.

## Performance & build-speed discipline

Keep frames, bakes, builds and gates fast by default — do not rely on later cleanup passes:

- **Cache per-frame work by state keys.** Never rebuild UI layouts, egui meshes/galleys, road corridors, GPU light/sky/shadow passes, or scene spatial lookups on unchanged frames. Any new render-pass cache must also be cleared in standalone `capture_scene` so captures stay stateless.
- **Cull and early-out on the GPU.** Gate zero-weight shader effects, skip shadow/occlusion fetches for back-facing or out-of-range fragments, enable `Face::Back` culling on closed geometry (`Blocks`, `Trees`), and avoid per-frame buffer clones or dynamic allocations.
- **Keep hot sim and baking paths O(1)/bounded and allocation-free.** Prefer indexed lookups, AABB/bound pre-checks, lazy allocations, and reusable scratch buffers over linear scans or per-tick heap churn; reuse compiled Luau bytecode and live VMs across ticks.
- **Protect compile and link speed.** Never split crate feature sets between `[dependencies]` and `[dev-dependencies]` (doubles compile/link size), keep `build.rs` `rerun-if-changed` lists strictly to real inputs (do not widen `VALLEY_BUILD` to unrelated sources), and keep integration tests consolidated in existing `tests/*.rs` binaries.

## Testing discipline (keep the suite fast and high-signal)

The repository previously accumulated a 2.4x test-to-production ratio that slowed builds and spawned loops of test-only PRs. Follow these rules strictly:

- **Test what you build in the same PR.** Never open a standalone `test/*` follow-up PR to add extra assertions, boundary pins, or coverage for previously merged code.
- **Keep tests lean: 1–3 high-signal tests per feature** covering the main behavior, core invariant, and primary failure path. Prefer adding tests to an existing test binary rather than creating a new top-level `tests/*.rs` file (each adds link time).
- **Assert budgets and ranges, not exact counts.** For draws, bytes, triangles, ticks and positions, check a limit or a range (at most N draws, delivered by tick T), so changing the default valley does not mean re-pinning traces. Pin an exact value only to guard a proven bug.
- **Wait for the engine, not the clock; never sleep.** A test waits for a tick or an event and steps as fast as the machine allows ([the rule](docs/testing.md#what-we-verify-now)). Never add `std::thread::sleep` in `src/` or `tests/`.
- **Reuse shared fixtures and skip wasted test work.** Reuse `GpuShared` (only allocate a private atlas/shadow target when testing those), cached valley/SQLite bakes (`river_valley()`, `Package::with`), and cached dispatch checks; compare raw `readback()` pixels instead of PNG-encoding; run tick-waiting `--drive` traces at `speed=4` with low `hz` (`4`–`5`) instead of burning extra rendered frames; use `rayon` for independent multi-case sweeps.
- **Do NOT add any of the following test categories** (removed in the test-reduction sweep):
  - **Adversarial / fuzzing tests on internal CLI, JSONL, or save-slot parsers** (oversized lines, 200-level JSON nesting, CRLF byte counting, surrogate escapes, symlink/FIFO/TOCTOU races, foreign empty SQLite files, flag-vs-filename parsing order).
  - **Mutation-test survivor pins or 1-ULP float boundary pins** (e.g. `f32::next_down`, exact ULP rounding, tie-breaker order pins that do not reflect a user-visible bug).
  - **Exact error-wording pins, refusal-precedence permutations, or JSON schema field-by-field pins.** Check that an invalid input fails (or returns an error), not the exact phrasing or ordering between two unrelated malformed fields.
  - **Redundant "read-only / refused command left state byte-identical" matrices** across every combination of command, fixture, and trial mode. Test immutability once at the core boundary, not per feature.
  - **Combinatorial test matrices** that repeat the same logic across every direction, worker count, display rate, or flag permutation unless fixing a proven bug in that specific axis.

## Keeping the roadmap clean

- [docs/game-roadmap.md](docs/game-roadmap.md) and [docs/roadmap.md](docs/roadmap.md) hold each item, its tick and **one status line**: what works in the default valley and what is missing. Neither is a progress log. Evidence and detail live in the PRs.
- The feature PR that changes an item's standing rewrites that item's status line, or ticks the item with the PR number and the observable evidence. Replace the line; never append to it. Do not open docs-only PRs to record progress.
- **Never add review follow-up nitpicks, mutation-test items, or test-only checkboxes to either roadmap.** If a real bug is found in review, fix it in the PR or open a GitHub Issue.
