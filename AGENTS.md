# Working on the engine

- Start with the [engine roadmap](docs/roadmap.md). In any PR that changes
  milestone progress, update the affected phase, status and next check.
  Link evidence before marking a milestone passed.
- Read [the game direction](docs/design.md), [engine targets and open
  questions](docs/engine-direction.md) and the relevant section of the
  [concepts reference](docs/concepts.md). Pick a player-visible question
  and a way to test it. The list is not a feature backlog.
- Start at settlement zoom with roofs on. Prioritize readable buildings,
  terrain, movement, supply routes and defensive approaches. Treat interiors
  and cutaways as secondary unless a specific strategy decision needs them.
- Keep player and editor actions accessible to agents through the same
  engine rules. Include a replayable example and an observable result.
  Follow [the session and verification guide](docs/testing.md).
- Run routine playthroughs yourself. Use [the offscreen viewer](docs/testing.md#drive-the-viewer-without-a-window)
  to exercise real controls, assert outcomes and inspect captures from the
  changed build. If a necessary action or observation is missing, add it
  and a regression test instead of asking the user to run the check.
  Separate that evidence from subjective playtesting and OS-specific checks.
- Work on feature branches and open pull requests. Never push to main.
