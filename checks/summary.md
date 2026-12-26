# Checks at 9b7837bf6a45cf8f5399b030bd6874dfb2e256c0

Source remained frozen throughout this verification/publication pass. No
native audio playback or extra agents were used. All Cargo invocations went
through `LANE=sound26 bash ~/strategy-orch/lock.sh light|heavy COMMAND` in the
assigned worktree with its own target directory.

| Check | Result | Evidence |
| --- | --- | --- |
| `cargo fmt --check` | passed | completed before first push, local lock log |
| `cargo clippy --locked --all-targets -- -D warnings` | passed | completed before first push, local lock log |
| `cargo check --locked --no-default-features` | passed, existing warnings | completed before first push, local lock log |
| `cargo build --locked --release --bins` | passed | immutable binary pair identified by [hashes](../release-sha256.txt) |
| `cargo test --locked` | **876 passed, 0 failed, 224 ignored** | [full log](regular-suite.log) |
| Named saved siege day | **1 passed** | [full log](siege-day.log) |
| Named siege-day draw/outcome comparison | **1 passed** | [full log](siege-outcome-comparison.log) |
| Both listening traces | no command errors; **0 audio faults** | [environment replies](../results/environment.jsonl), [contact replies](../results/actions.jsonl) |

Completed named GPU commands (each a separate heavy-lock invocation):

```sh
cargo test --locked --test luau_binding one_script_runs_a_siege_day_from_the_report_to_the_repair -- --ignored --exact --nocapture
cargo test --locked --test luau_binding a_siege_day_is_the_same_with_every_frame_drawn -- --ignored --exact --nocapture
```

The named runs set `TMPDIR=~/hands-on-sound26/test-tmp` using its absolute
path. Initial setup invocations were cancelled and are not counted as test
results; the linked completed logs above are authoritative.

The saved-day test verifies the default valley's morning report, production
and shortage, muster, night breach/fight, dawn repair and save/reload outcome.
The comparison test runs the same day with replies-only versus every-frame
drawing and asserts equal PNG, traffic, people, minute and script replies.
This is a presentation-mode comparison, not a separately built main-versus-head
comparison. Independent before/after listening is outside these measurements.

The full ignored GPU suite was not run here. Hardware/device playback and
perceptual audio quality are not certified by these checks. No Final-gate
status was changed.
