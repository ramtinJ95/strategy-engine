# Working on the engine

- Read [the game direction](docs/design.md), [engine targets and open
  questions](docs/engine-direction.md) and the relevant section of the
  [concepts reference](docs/concepts.md). Pick a player-visible question
  and a way to test it. The list is not a feature backlog.
- Keep player and editor actions accessible to agents through the same
  engine rules. Include a replayable example and an observable result.
  Follow [the session and verification guide](docs/testing.md).
- Separate automated evidence from what still needs human playtesting.
  For visual changes, inspect captures from the changed build.
- Work on feature branches and open pull requests. Never push to main.
