# Working on the engine

## Priorities

- Start with the [engine roadmap](docs/roadmap.md). Focus strictly on **Milestone A (Playable Riverside Valley)** until it passes and game development starts. Do not spend work on **Milestone B** (generated caves, 16k-resident stress certification, crash-recovery/regrowth hardening, hardware VRAM certification) unless explicitly asked.
- Read [the game direction](docs/design.md) and [engine targets](docs/engine-direction.md). Every PR should visibly or functionally move us closer to playing *A siege on the river*.
- **Build physics and building blocks, never mechanics hardcoded per thing.** This applies to every PR. A feature belongs in a general system (physical rules, materials, flow, structure, navigation, parts that compose), and each building, good, unit, road or scene is data that uses it. Do not write a code path that only works for one named thing. If a change only handles the case it was written for, generalise it before opening the PR.
- **Visual quality and readability come first.** Start at settlement zoom with roofs on. Prioritize real art/asset construction, lighting, terrain, water, bridges, walls/gates, silhouettes, structural breaches, and responsive viewer controls. Treat interiors and cutaways as secondary unless a specific strategy decision needs them.
- **No isolated `--*-fixture` CLI flags.** Every rendering, lighting, weather, wear, damage, or gameplay feature must be integrated into the default viewer and compose cleanly with existing features. Do not build features behind one-off mutually exclusive fixture flags.
- **Keep streaming active.** New Milestone A gameplay, terrain, and persistence features should work cleanly on the streamed landscape rather than assuming an isolated throwaway fixture.
- **Every control is a typed command.** Each new player or editor action gets a typed engine command with an observable result. The viewer UI and the offscreen driver (`--drive`) call the same handler, so agents can exercise anything a player can click. No hidden agent-only rules.
- Work on feature branches and open pull requests. Never push to `main`.

## Workflow discipline

- **Ship vertical-slice progress, not micro-plumbing.** Every PR should clearly advance a concrete Milestone A deliverable or visible viewer capability.
- **Inspect what you render.** When a change is visual or interactive, exercise real controls in the offscreen viewer (`--drive`), assert the main outcome, and visually inspect captures from the changed build before opening a PR.
- **Keep PR reviews focused on real defects.** Block only on actual bugs, broken visuals, or architectural regressions. Never dump mutation-test survivor lists, 1-ULP float checks, or error-wording nitpicks into PR reviews or `docs/roadmap.md`. Fix real bugs in the PR before merging.
- **Fast local verification:** Run `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` (plus targeted ignored capture tests when changing rendering/viewer code). Also run `cargo check --locked --no-default-features` so the headless build keeps compiling. Do not run release sweeps, `--no-default-features` tests, or multi-km stress suites unless you changed those specific subsystems.

## Testing discipline (keep the suite fast and high-signal)

The repository previously accumulated a 2.4x test-to-production ratio that slowed builds and spawned loops of test-only PRs. Follow these rules strictly:

- **Test what you build in the same PR.** Never open a standalone `test/*` follow-up PR to add extra assertions, boundary pins, or coverage for previously merged code.
- **Keep tests lean: 1–3 high-signal tests per feature** covering the main behavior, core invariant, and primary failure path. Prefer adding tests to an existing test binary rather than creating a new top-level `tests/*.rs` file (each adds link time).
- **Do NOT add any of the following test categories** (removed in the test-reduction sweep):
  - **Adversarial / fuzzing tests on internal CLI, JSONL, or save-slot parsers** (oversized lines, 200-level JSON nesting, CRLF byte counting, surrogate escapes, symlink/FIFO/TOCTOU races, foreign empty SQLite files, flag-vs-filename parsing order).
  - **Mutation-test survivor pins or 1-ULP float boundary pins** (e.g. `f32::next_down`, exact ULP rounding, tie-breaker order pins that do not reflect a user-visible bug).
  - **Exact error-wording pins, refusal-precedence permutations, or JSON schema field-by-field pins.** Check that an invalid input fails (or returns an error), not the exact phrasing or ordering between two unrelated malformed fields.
  - **Redundant "read-only / refused command left state byte-identical" matrices** across every combination of command, fixture, and trial mode. Test immutability once at the core boundary, not per feature.
  - **Combinatorial test matrices** that repeat the same logic across every direction, worker count, display rate, or flag permutation unless fixing a proven bug in that specific axis.

## Keeping the roadmap clean

- Update [docs/roadmap.md](docs/roadmap.md) only when a milestone item moves or completes, citing the PR number and observable evidence.
- **Never add review follow-up nitpicks, mutation-test items, or test-only checkboxes to `docs/roadmap.md`.** If a real bug is found in review, fix it in the PR or open a GitHub Issue.
