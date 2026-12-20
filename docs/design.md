# Game design

At dusk, the last load of grain is still on the river road. From the castle
terrace you can see the carriers coming up the switchbacks. Something is
moving in the trees below them. Do you send the gate guard down to escort
the carriers, or close the gate and face winter with what you have?

The ambition is for the player to remember **why they built that road**.
It saved a long walk to the mill every morning. Tonight it might cost them
the gate.

## Creative direction

Grow a small colony into a bustling medieval town with a castle of its
own. At first, a good site means shelter, firewood and a short walk to
food. As the town grows, the same patch of high ground might be the only
place for a keep. Is it worth moving the oldest homes to put it there?

Beyond the walls lies the possibility of a crown. Even then, power should
depend on the settlement. Sending help to a neighbouring lord means
deciding which people and provisions can be spared at home.

### A place you shape

Place buildings freely and draw the major roads yourself. Follow the river
for an easy haul, climb to a defensible terrace, or spend precious space
on a second way out. The engine fits secondary paths and local decoration
around those choices. It should show where a doorway will connect before
you commit. If there's no way through, show the obstruction and leave the
decision with you.

See the [engine direction](engine-direction.md) for how building plans,
generated roads, weather and persistent damage should fit together, and
which design questions to revisit when testing them.

Artists make the pieces: timber bays, stone foundations, roof sections,
doorways and steps. Procedural construction fits them to the site. A lane
can widen where paths meet, grass can grow along the quieter edges, and
stairs can pick up a path at a terrace wall. A villager carrying flour
should put their feet on the same steps you saw from above. A decorative
barrel should never quietly close the lane.

### A miniature you can read

Look down at an angle into a painterly, fully 3D world. Warm roofs and
exposed timber stand out against pale stone, deep foliage and the cool
shadow of riverside cliffs. Pan and rotate to look behind a tower. Zoom in
to watch a delivery, then pull back toward an overhead view to see how
the terraces connect. Keep the horizon out of frame.

At settlement scale, recognise the mill by its silhouette and trace the
road to the gate without selecting either. At night, let hearths and
torches draw the eye, but keep the breach, the approaching horde and the
route back to safety legible outside the pools of light. Sound can call
attention to danger; the scene should still tell you where it is.

The player manages a settlement, not individual rooms. A queue of carts
outside the mill should tell you more about a supply problem than a look
inside it. Give roads, working yards, entrances and defensive approaches
the detail needed to make decisions with the roofs on.

### The cost of holding on

- **Goods have a location.** A full granary does little for a hungry
  household beyond a broken bridge. Let the player trace a missing meal
  back to a delayed delivery, a blocked route or an empty store.
- **Soldiers have day jobs.** Calling up the miller buys another defender
  at the cost of tomorrow's flour. Losing that defender leaves a hole in
  the community long after the fighting stops.
- **Seasons change the value of time.** Long summer days invite building,
  scouting and distant raids. Short winter days leave less time to haul
  fuel or repair a wall before a longer night.
- **Hold until dawn.** The horde persists beyond a single battle. Scouting
  and raids should change what you know and what you face. Preparation
  matters, but a timely retreat or a well-placed reserve can still save
  the colony.
- **Give survivors a way back.** Losing a district should leave a difficult
  decision about what to save and where to rebuild. Getting everyone
  through winter behind a shorter wall should feel like a victory.

## A siege on the river: proposed mechanics

**Morning.** A scout finds monsters gathering in a wooded hollow. Try
dating a report twice: when the scout saw the horde and when the scout
got home. A washed-out crossing delays the news. On return, mark the
last known position and the age of the sighting, not the horde's current
position. Is there still time for a raid? You keep the raiders in the
fields to bring in grain.

**Dusk.** Keep the carriers working and muster the rest of the levy at
the lower gate. A small standing guard covers the approach while villagers
collect weapons and climb down from the terrace. Call the levy too early
and grain stays in the fields. Wait too long and the guard faces the
first rush alone. Compare calling up a carrier now with letting them
finish the trip. Show who left work, where their grain ended up and
which bakery will run short. A survivor standing down is the same
person who left the job.

**Night.** Give squads orders in real time, with the option to pause.
Spears hold the narrow gate while archers cover the bend. Fast attackers
slip up a side path as a heavier group breaks through the palisade. Send
the reserve to save the mill, or fall back to the terrace stairs and
protect the homes above. The closer sunrise is, the more attractive it
becomes to trade ground for time.

**Dawn.** Surviving monsters withdraw to the hollow. They have fewer
fighters for the next assault, but you have fewer hands for repairs.
If you gave up the mill, do you use the timber to rebuild it, patch the
gate or shelter displaced families uphill? A scout can check whether
the remnants are already gathering for another night.

## Still undecided

- How much control over doorways and secondary paths makes a layout feel
  personal without turning each doorstep into a chore?
- Should players protect essential work by exempting a workshop, choosing
  individual defenders or setting a muster size?
- How reliable should a scout's warning be, and how long should a successful
  raid make a route safer?
- When is recovery no longer possible?
- What would make accepting help from a lord worth the obligations that
  come with it? Can you choose to remain a vassal rather than seek the crown?

## What we can test today

We're building the [Rust engine](../README.md) first. The [live viewer](../scenes/viewer.jpg)
lets you orbit the settlement, drag buildings and rotate them in quarter turns.
Try the [courtyard](../scenes/courtyard.json): resize a house, adjust its
roof or exclude it from the road network. Watch the route change without
editing a single bend. On the [hillside](../scenes/hillside.jpg), follow
a test walker around the fountain and up the only stairs to the mill.
The [switchback](../scenes/highroad.jpg) lets us compare a solo trip with
a group queuing at the bends. These are isolated traffic trials. The
headless sandbox can inspect and render the same layouts. Sites are
level rectangles and the buildings are procedural stand-ins. There is no
population, economy or combat yet.

Agents can run isolated sessions in parallel. Give each the same
[market road layout](../scenes/terrace.jsonl), move the fountain in one
and compare the bakery and mill paths. Keep future player actions
similarly replayable. See [agent control and quality checks](testing.md)
for the protocol and how to test the controls themselves.

## Questions for human playtests

- Where do you expect the bakery path to go if you move the fountain?
  Can you select the same building after rotating behind it? Does zooming
  keep the point you were watching under the pointer?
- In a 3D trial, can you follow a carrier from the mill to the terrace
  after rotating the camera? What disappears at night?
- With the same sighting but a longer trip home, do you change when you
  muster? Can you tell old intelligence from a current threat without
  mistaking an unreported area for a safe one?
- After a siege, what would you change about the town you built? What
  makes you want to stay and rebuild?
