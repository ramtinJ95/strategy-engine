# Waiting dependency, not an immediate grant

Fix round for PR #499. Source: `0aa6775ad65acf476bd6777f595d63d888658280`.
Before: `3ac773ee830b7936c664c4ffe5830dfc1c84b29b`.

![Same paused tick and camera, after the real Passage click](chain-before-after.png)

The exact supplied `q-plain.jsonl`, unmodified at 10 Hz, reaches tick 15763
with the natural chain **Aylmer → Fenna → Hanna**. Fenna is queued, not
currently proceeding. Aylmer now reads “Waits for the crew of Carrier Fenna”;
his Passage and Fenna's waiting pin say **“also waits for Hanna's crew”**.
The real link still finds Fenna and preserves Aylmer's selection. It does not
add Hanna as another pin or walk the queue recursively.

The supplied `chain-onward.jsonl` is replayed with only its two clicked
Passage labels updated to match the changed text. At tick 16483 Fenna is
still waiting; at tick 17443 she is actually walking, and “passes first”
returns. Selecting Fenna at the original paused tick still identifies her
direct dependency, Hanna, who really is proceeding.

The shared card/pin classification reads existing target held, walker-yield,
crew-yield and waiting state. A stopped target uses the existing lane's
`stops` answer and a Blocked sign, not an invented route/gate cause. Hold and
walker waits use Waits signs. The tooltip is neutral “Find this crew”. No
arbitration, scheduling, movement, scenario or saved-state change.

## Evidence

- `q-plain-before-after.png`: exact supplied input, default fixed camera.
- `chain-before-after.png`: same camera and tick after the real click.
- `middle-selected.png`: select that same Fenna; her direct dependency is Hanna.
- `onward.png`: at tick 17443 Fenna moves; the cue changes with the actual grant.
- `single.png`: straightforward Hanna case remains a proceeding crew.
- `comparison.txt`: **136 frames** retain identical traffic, camera, roads,
  clock, selected carrier, selected site and cutaway between both builds.

All listed stills inspected from the changed release build. Toolbar changes
belong to #498 and were not merged or edited in this branch.

## Checks

All cargo commands used the `right26` light/heavy lock and this worktree's
target directory. Passed:

- `cargo fmt --check`
- `cargo clippy --locked --all-targets -- -D warnings`
- `cargo check --locked --no-default-features`
- `cargo test --locked --lib live_crew_passage_shows_a_waiting_dependency -- --ignored --nocapture`
- `cargo test --locked --lib live_returning_carrier_explains_the_current_crew_trip -- --ignored --nocapture`

The lean new regression uses only ordinary Restock/Order controls in the
default valley, verifies the real chain, clicks its link, keeps selection,
and observes the later grant. No forced simulation state or new fixture.
Full suites are left to the orchestrator's fix-round gate.

Timeline: start 03:18; implementation 03:20; checks/build queued 03:21;
release and replay 03:23; named GPU checks passed and one source push 03:24.

Release pair in `/home/ramtinj/personal/strategy-engine-wt/gate/target/release/`:

- `strategy-engine`: SHA256 `74725d3ef2068458b521277a5812883177be919f47325355968a04f727e73e77`
- `dispatch-check`: SHA256 `f2291af6c0c543bab144a160a48e83ff6dc454505b006456d6214b12cd4a7f69`

#422 remains open. The game-side road rule is still the owner's decision.
