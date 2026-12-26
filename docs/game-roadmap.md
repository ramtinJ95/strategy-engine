# Game roadmap

We build [*A siege on the river*](design.md) one slice at a time, on the engine that the [engine roadmap](roadmap.md) describes. A slice is a part of the game that the owner can play in the default valley.

- The owner picks the current slice. This page lists no later slice until the owner picks it.
- A slice ends at its exit check, played in the default valley with roofs on.
- A step names each engine mechanism that it needs. An engine mechanism that no step names is not started.
- The rules of the game live in strict Luau and in data under `assets/`.

---

## Current slice: the first playable siege

*Target: start a game in the default valley and play one day and one night to dawn without any setup by hand. Whom the player calls from work changes who eats, who holds the gate, who falls and what dawn has to repair.*

**Where it starts.** `assets/scripts/siege-day.luau` plays the day that passed Milestone A. `tests/traces/live-day.jsonl` places the three raiders, adds fuel and sets the rain by hand. The script names the three people of the levy and the one palisade part that the raiders break. The raiders leave after the first person falls. Villagers cannot strike.

**Steps, in order:**
- [ ] **A night that starts by itself:** A new game brings its raiders, its stock and its script. The player places nobody, restocks nothing and sets no weather.
  - *Not started.* The bundled new game starts on the built-in rule with no script. A script cannot bring a person or a good into the valley.
- [ ] **Defenders who fight:** People called to the gate strike the raiders they see. The player chooses who is called with the group order. Both sides can lose people.
  - *Not started.* The villager kind has no strike in `assets/villagers.json`, and the script names its levy.
- [ ] **An outcome to read at dawn:** Raiders choose what to strike from what they see. They stop when they are beaten or when day comes, not after the first fall. At dawn the player reads who fell, what broke and which work stands still.
  - *Not started.* The script names one part to break. Nothing tells the player how the night ended.
- [ ] **A second night on the same save:** The raiders that lived come again. The settlement meets them with the people and the stock that it has left.
  - *Started.* A rule remembers by marks that the player sees and sets on the cards (`assets/marks.json`), saved with the valley; `marked-levy.luau` musters whoever carries `levy`. Nothing counts the days, and the raiders that lived do not come again.

**Exit check:** Start the same game twice through `--drive`. In the first run, call the miller to the gate at dusk. In the second run, let the batch finish. The two runs differ in the bread eaten, the defenders at the gate, who fell and what dawn repairs. Each difference reads at settlement zoom with roofs on. Neither trace places a person, adds a good or sets the weather.

**The owner still decides:**
- How a rule remembers across nights: marks on people and sites that the player can see and set, or a store that only the script reads.
- Who brings raiders into the valley: the data that a new game starts from, or a script voice.
- Whether the default valley opens on this game.

---

## Keeping this page current

- Each open step carries **one status line**: what works in the default valley and what is missing. The PR that changes a step's standing replaces that line.
- Tick a step only when it is merged on `main`, with the PR number and the observable evidence in one sentence.
- **This page is not a progress log.** Evidence and detail live in the PRs.
