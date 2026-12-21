# Spillway measurements

Can a settlement rely on a river continuing past the first hollow?
An accepted river keeps every receiver up to the [map outlet](testing.md#where-the-river-goes).
Not every reach is suitable for a settlement.

## Paired sites

Run `cargo test --locked --release --no-default-features --lib river_lengths -- --ignored --nocapture`.
Each `ROW` gives side, seed, site, edit index, source, receiver chain,
fit work, then either a rejection or arc, wet length/area and lake metrics.
`MOVES=1` adds edits: 1 raises discharge to 1,500 L/s, 2 raises runoff
to 21 mm/day and 3–6 move the source east, south, west or north. Skip
the pass band. The tables here use edit 0.

Eight high points per seed, height ≥4 m, at least 20 m from the frame,
|x| ≥24 m, peak 14, half-pass 10, 1,450 L/s and 20 mm/day. Both ranges
have 512 paired sites per side. Compare `b0ea64d` → `0af7935` →
`d898f69` → `c3491c3` → now: **1,817 → 1,741 → 1,563 → 1,448 → 1,463
of 3,072**. The survey tables below record the pre-retry measurements
at `c3491c3`; see [over-rejected channels](#over-rejected-channels) for
the delta.
All accepted courses reach their final receiver. No cheaper short pool.

Length is the farthest shortest walk from the spring along shared edges
of wet metre samples, **not** the smoothed centreline arc. It can shortcut
across a lake or follow its far shore. Columns give p25 / median / p75 /
p90 / max in metres; percentile index = floor(p × count).

| Side | Seeds | Accepted | `d898f69` (m) | `c3491c3` (m) |
|---:|:---|---:|---|---|
| 96 | 0–63 | 183 → 175 | 25 / 29 / 34 / 44 / 59 | 25 / 28 / 34 / 44 / 59 |
| 96 | 100–163 | 186 → 169 | 24 / 28 / 34 / 45 / 72 | 24 / 28 / 34 / 44 / 72 |
| 192 | 0–63 | 283 → 263 | 44 / 69 / 99 / 133 / 258 | 43 / 68 / 98 / 132 / 258 |
| 192 | 100–163 | 285 → 264 | 42 / 66 / 102 / 138 / 232 | 41 / 68 / 104 / 142 / 232 |
| 384 | 0–63 | 317 → 290 | 78 / 138 / 211 / 275 / 595 | 77 / 137 / 208 / 266 / 595 |
| 384 | 100–163 | 309 → 287 | 69 / 141 / 229 / 329 / 593 | 66 / 140 / 235 / 327 / 593 |

One primary reason per rejection; don't count the extra drained-cut or
outer-flank diagnosis twice. The last column is for release edits of
accepted reference sites, **not** all candidate sources.

| Reason | 96 | 192 | 384 | 8,000 L/s, all sides |
|---|---:|---:|---:|---:|
| Escape beyond corridor | 266 | 178 | 106 | 88 |
| Uncontained after restoring bank | 17 | 30 | 23 | 32 |
| Spring | 104 | 53 | 45 | 0 |
| Cut >4.5 m | 190 | 56 | 9 | 14 |
| Frame / interior taper | 28 / 16 | 0 / 9 | 0 / 12 | 9 / 18 |
| Lake extent | 0 | 27 | 99 | 0 |
| Disconnected bank | 2 | 3 | 3 | 17 |
| Rising or shallow bed / invalid stage | 3 / 1 | 1 / 0 | 1 / 0 | 35 / 10 |
| Overlap / cross-fall | 3 / 2 | 13 / 15 | 39 / 13 | 15 / 21 |
| Unconnected sections / disconnected water | 34 / 1 | 71 / 3 | 56 / 3 | 222 / 6 |
| Capacity at 5 m/s / wider section needed | 8 / 5 | 17 / 19 | 20 / 17 | 19 / 38 |
| Flux did not converge | 0 | 2 | 1 | 0 |
| Changed footprint / sill disconnected | 0 | 0 | 0 | 12 / 5 |

## Which hollows fill?

A submerged station or native metre sample within 2 m of a flat segment
marks its entire equal-head run before excavation. Use the same mask for
sizing, filling, thalweg and finished-bed checks. Reject new or missing
submerged flats after widening. Try both lake profiles (1.40, 1.85 m)
before a drainage cut.

**One preservation rule:** every submerged native sample at a station
level belongs to the pool at that level. This includes projections
clamped to the end of a slope, even without a flat segment. Outside the
moving section there can be no other submerged native ground. Preserve
each (x, z, controlling head) exactly on a release edit or reject it.
Excavated depth can change. Only a pool-free reference can fall back to
a different pool-free cut.

Independently walk the published level water outwards from flat reaches
and match bed + depth to station levels within 0.00001 m. Count distinct
levels over submerged native ground, one m² per sample, excluding the
excavated channel where native ground was above water. Compare the
whole coordinate → head map and every station flag. Zero disagreements.
The prior census counted **flat reaches only**; not every change in the
lake count is a new body of water.

| Side | Accepted | With pools | Pools | Submerged m² |
|---:|---:|---:|---:|---:|
| 96 | 369 → 344 | 18 → 41 | 18 → 50 | 269 → 334 |
| 192 | 568 → 527 | 120 → 125 | 127 → 135 | 27,184 → 27,597 |
| 384 | 626 → 577 | 247 → 229 | 320 → 301 | 235,921 → 209,256 |
| Total | 1,563 → 1,448 | 385 → 395 | 465 → 486 | 263,374 → 237,187 |

**Rejected experiment:** try the unsmoothed, wandering 1.40 m lake
before the first channel cut. That gives 1,456 fits, 435 pool maps,
542 pools and 263,735 m². But it loses previously flooded coordinates
or heads on 15 accepted maps, including 384/60 [32,116]. At 384/147
[−152,4] it still fails at [−173,−80] (unconnected sections). The
3,864 m² lake from the earlier build is still lost there. Keep eight
profiles and document the limitation.

| Side / seed | Source | Current result |
|---|---|---|
| 96 / 19 | [28,−28] | 5 m² at an endpoint. Reject 8,000 rather than drain it. |
| 96 / 121 | [28,−28] | Reject: restored bank would leak at [24,−26]. |
| 384 / 15 | [−148,−172] | New reference cut has no pool; still none at 8,000. |
| 384 / 124 | [−116,0] | 2,999 m², unchanged at both release extremes. |
| 384 / 145 | [76,−56] | 3,234 + 308 + 2 m² at both extremes. |
| 384 / 142, 108 | [68,140], [−156,96] | 5,042 and 1,948 m²; 50 fits, 8,000 rejects unconnected sections at [65,138] and [−174,48]. |
| 192 / 131 | [−40,36] | 429 m². All six former channel profiles still reject overlap. |
| 384 / 44 | [132,4], [160,44], [88,88] | All nine points x=155, z=134…142 still 0.911 m on each map. |
| 384 / 123, 128 | [−80,60], [64,−48] | 2,009 and 5,172 wet points; lengths 440 and 195 m. |

## Where a rapid is allowed

**Choose a calm reach for a mill, bridge or settlement.** The stage
comes from projecting onto the fitted course, or from the controlling
saddle in a connected bay. It never depends on speed.

The read-only [`calm_reach` query](testing.md#compare-the-crossing-with-the-spring)
compares neighbouring wet surface elevations in a chosen window. It reports
the first grade strictly above the [confirmed calm-reach
limit](roadmap.md#a2-streamed-river-valley-bridge--placement-controls) of 0.15 m/m
([`CALM_REACH_LIMIT`](../src/terrain/calm_reach.rs)). It does not change
the solver, test terminal-basin shape or reject a site. The solver’s
component and station checks below measure something different.

Identify the moving section before solving any currents. At the projected
station, take the fitted cut on level ground down to 2.5 cm, including
the receiving shelf and the capacity pass. This is a half-width, not the
Gaussian's e-fold radius. Walk outwards from the 0.90 m core through wet
samples within that width. Distance from the thread must not decrease.
A step of length r can advance at most 1.5r along the course; no diagonal
through a dry corner. Split the inside of a hairpin where adjacent
tangents oppose. Other water is still, **exactly zero** at grid vertices.

For each four-connected still component, find every moving vertex in
eight-way contact with it. Project each onto the thread and take the
**maximum single-segment grade** (head drop divided by horizontal length)
over those contacts. This is neither a reach average nor the measured
water-surface slope at the edge. Up to 0.3 m/m, require a
3 cm band over the whole component and a 3 cm limit on each contact.
Restore the bank under a failed pocket, then recheck containment, cut
grade, connectivity and sections. Reject unsafe profiles. This also
removes uncontrolled submerged native ground, **regardless of grade**.

On steeper reaches the model draws cascades. It does **not** guarantee
level water on the apron. On 374 accepted sites, 560 such components
(1,729 vertices) exceed the calm limits. Even a shallow sheet on a bank
can have a steep sideways step. For example, 192/124 [−32,60] has
2.5 cm of water north of the channel. The 45 cm step from [−36,55]
to [−36,56] is a bank artifact, not a navigable rapid.

One steep inlet can exempt a whole connected bay. At 384/131 [76,28],
a 0.379 m/m segment tags 187 still vertices; the largest contact jump
is 0.216 m. Conversely, measure the local surface grade as the steepest
stage difference per metre from any moving contact to another moving
eight-neighbour. **Eight pockets on seven accepted maps** have surface
grade ≤0.3 m/m but retain these jumps:

| Side / seed | Spring | Contact jump (m) |
|---|---|---:|
| 96 / 148 | [−28,20] | 0.297 |
| 192 / 8 | [−72,−76] | 0.219, 0.280 |
| 192 / 24 | [−72,−8] | 0.199 |
| 192 / 104 | [−44,−4] | 0.125 |
| 192 / 140 | [60,−52] | 0.252 |
| 384 / 100 | [−124,−172] | 0.319 |
| 384 / 137 | [−160,136] | 0.185 |

All wet neighbours, including diagonals, still have to pass the section
tests. For an edge of length r, a fall above 3 cm needs downstream travel
above 0.05r along the intervening course chord. Bound the fall by the
maximum grade on those segments times the arc between the projections,
plus 0.00001 m. Beyond 2.5r of arc (1.75r if either point is >2.5 m from
the thread), also limit it to grade × r + 0.03 m. Keep the per-metre
limit clamp(2 × grade, 0.03, 1.8) and reject remote or borrowed contacts.

The [independent oracle](../src/terrain/hydrology/tests.rs) projects
the wet vertices onto the polyline and reconstructs the level-bed cut,
capacity width, shelf, divides and outward connectivity without reading
current. It checks the resulting still components before comparing the
published velocities. A dry neighbour on an opposing section might have
receded after the split. Only within one lattice step of such a divide
may a predicted moving vertex be still, never the reverse. Of 764,407
wet vertices, 78 were in that band and one stopped: [−172,50] at 384/147
[−156,60]. Check the enlarged pockets too. Dry vertices must be still.

The oracle also checks travel, arc, bend and contact limits. Maximum stage
step across the course (absolute chord projection ≤0.05r): **0.029985 m**
at 96/57 [24,−8]. Along it: **2.420713 m** at 96/122 [−28,−20].
The chord is not the local current. Using the higher endpoint’s published
direction instead (same projection threshold, both endpoints moving),
the largest across-current step is **0.506 m** on the sharp inside bend
from [76,−54] to [76,−55] at 192/17 [72,−56].
These are edge steps, not slopes or a guarantee about visual appearance.

### Why stop at grade 0.3?

Apply the new section mask to the 1,563 accepted fields of `d898f69`
before repair. Count still components outside the 3 cm band or contact
limit. Each cell by side is affected maps / vertices (nominal m²).
Count a component with any submerged native ground as native first,
otherwise any minimum-depth point as a sheet. Maps can appear in
multiple rows.

| Group | Maps | Components | m² | 96 | 192 | 384 |
|---|---:|---:|---:|---:|---:|---:|
| All | 482 | 716 | 2,728 | 89/377 | 181/992 | 212/1,359 |
| ≤0.1 | 13 | 13 | 105 | 5/39 | 1/5 | 7/61 |
| >0.1–0.3 | 36 | 40 | 423 | 5/33 | 14/81 | 17/309 |
| >0.3–1 | 387 | 547 | 1,688 | 57/157 | 148/677 | 182/854 |
| >1 | 84 | 116 | 512 | 28/148 | 35/229 | 21/135 |
| Native | 104 | 107 | 1,230 | 24/175 | 38/350 | 42/705 |
| Sheet | 385 | 571 | 1,442 | 63/184 | 148/631 | 174/627 |
| Other | 36 | 38 | 56 | 10/18 | 10/11 | 16/27 |

Only one component could dry without an exposed bank at the old bed.
Restoring native ground instead cleared that first check for 493 of 716.
Of the 223 left, only two could be level at the lowest contact while
covering the bed, staying below the dry shore and meeting every contact.
No invented sill. With the old current solve and normal profile retries,
restoring banks and rejecting unsafe fits everywhere lost **368**
sites (69/144/155). Restricting that rule to the 53 calm components
lost **18** (3/5/10); also requiring a control for submerged native
ground lost **76** in total (18/29/29). Fitting current on the narrower sections with the new solver and
backoff lost 45 more old sites but gained six new ones. Net cost:
115 sites (7.4%).

At 96/59 [−28,4] the 19-point component included 16 submerged native
samples and a 0.912 m step. Restoring it would leave water 1.534 m above
the bank. Reject. The 13-point sheet at 192/124 has a 1.072 m/m contact
and 0.182 m deficit after restoration. It remains a cascade limitation.
The two spring steps at 96/149 and 384/123 (1.903 and 1.132 m) advance
1.414 and 0.829 m down the thread. At 96/50 and 96/46, 0.853 and
0.484 m of fall correspond to 0.707 and 0.713 m along diagonal channels
at grades 1.206 and 0.679. None of those four pairs is a still pocket.
96/120 [28,−24] keeps the real diagonal chute: 4.418 → 2.827 m.

### Over-rejected channels

Dry corners no longer carry current. Near a narrow throat the effective
area can be much smaller than the wetted area. The capacity test and
the `flow / area >= LIMIT` seed check can reject a profile before the
joint solve. This is not proof that the original valley needs a fast river.
At 1,450 L/s, integrating the old `d898f69` wetted cuts every centimetre
gave modest bulk speeds (discharge / wetted area): 192/102 [−72,20]
2.28 m/s, 192/38 [72,40] 2.29 m/s and 384/37 [−52,0] about 1.46 m/s.
These compare nearby sections on different profiles, not identical cuts.
At the last site the nearest old survey slice is 1.57 m from the new
rejection point and gives 1.45 m/s.

Retries can also keep a map but drain or shrink a clean lake. Compare
individual native footprints at the reference release, not total wet area:

| Side / seed | Spring | `d898f69` → now (m²) |
|---|---|---:|
| 384 / 27 | [72,−60] | 2,173 → 0 |
| 384 / 115 | [−120,60] | 1,146 → 0 |
| 192 / 38 | [56,−44] | 372 → 0 |
| 384 / 31 | [112,24] | 3,580 → 554 |
| 384 / 131 | [76,28] | 1,649 → 872 |
| 384 / 27 | [104,44] | 952 → 546 |
| 384 / 151 | [−88,4] | 1,268 → 880 |

The last (eighth) **reference** profile now gets one more fit only if
the first failing transect's positive-direction capacity at 5 m/s is
below 91% of its flow, or its starting speed would be at least 5 m/s.
An opposed section alone is not a retry site. `Bank::capacity` raises the
target depth by up to 0.20 m at that transect, tapering smoothly to
zero 4 m away, before the usual cross-channel taper. This is a target,
not extra permission to cut. Discard the failed corridor and rebuild
from the same stations within the remaining profile and solve budgets.
Keep the original refusal if the refit fails within budget. The work
limit can instead stop the extra path walk, the refit itself, or the
later drained-crest diagnosis. That diagnosis starts a new attempt but
inherits the reduced whole-solve budget: near the limit it can report
`fit work limit exceeded` instead of the earlier capacity refusal.
No retry on earlier profiles, a successful reference, or a cut sized for
an edited release. No change to the speed seed.

At 1,450 L/s on the [paired sites](#paired-sites), 15 more lake-free channels fit
(1 / 5 / 9 by side). The 1,448 prior fits match `c3491c3` byte for byte
in station positions, heads, discharges, lake flags and every sparse bed
and water record. All 1,609 remaining refusals retain the same text.
Both 192 m examples above now fit; 384/37 still fails at [−46,−2].
These refusal comparisons do not extend to other releases on the 15 gains.
For example, the failure text changed for 192/102 and 384/45 at both
3,000 and 8,000 L/s, and for 96/125 at 3,000 L/s. Release pricing uses the ordinary
`Bed::Channel` targets, not the deepening bonus, so a larger increase can
fit when a smaller one fails: 96/125 refuses 3,000 but accepts 8,000 L/s.
All 15 accept 50, 200 and 800 L/s; three accept 8,000 L/s. Across
52,595 independently integrated sections on these references and edits,
the worst flux error was 8.930% and peak stored speed 4.549714 m/s
(rounded up).

At 50 L/s, 192/20 [68,−4] and 384/124 [−52,28] cannot fit a fresh
narrow cut. Check the moving section against the **retained bed**, not
the nominal width of the rejected cut. Both preserve the original
moving mask and directions. Integrate with the **edited** discharge
either way; maximum errors are 7.50% and 4.96% rounded up.

The seven historic lake changes above remain. Restoring them could
replace already accepted courses and release edits. That needs a
decision about compatibility before changing the profile order.

## Release and speed

There is one unknown speed at each moving vertex. Its basis is the
normalized interpolation of the course's central-difference tangents
(one-sided at the ends), not a free vector. The direction check allows
10⁻⁶ radians; maximum measured error **0.000003195°**. Largest turn
between adjacent nonzero currents **90°** (384/45 [68,132]); no opposed
neighbours. Peak stored speed **4.9999933 m/s**, 192/150 [−52,56].
No transverse velocity, minimum speed or post-solve speed clamp. The
logistic parameterization is a barrier at 5 m/s, not a smoothness
guarantee: five vertices reached at least 4.99 m/s in the reference sweep.

Integrate depth × downstream current on the finished, clipped facets.
Take eight transects per span including its start, sampling every
6.25 cm outwards to dry ground or 9 m on each side. Check every crossed
triangle edge: even a 1 cm probe can step over a spit at 192/137
[−64,12] and start counting a second arm. Exclude the last 6 m receiving
shelf, where flow tapers towards zero 2 m past the endpoint.

Seed speeds from discharge divided by measured effective section area.
Solve the shared linear flux constraints in log(v / (5 − v)) coordinates.
Keep each speed positive and below 5 m/s, including after f32 storage.
Allow neighbours to differ in proportion to the local bulk-speed ratio
(including the terminal taper). Project towards at most 8× that ratio;
reject a remaining discrepancy of 10× or more. This is not a uniform
speed guarantee. Among neighbours both ≥0.05 m/s the largest ratio
was 39.68× at the lake inlet lip on 192/23 [−52,64]: 3.235 m/s at
[−43,58] beside 0.0815 m/s at [−42,59]. The bulk ratio was 6.23. At the
very tip of a taper, ratios to nearly zero are not useful.

If a lower release cannot fit a narrower bed, retain the proven bed
and transect weights. Scale each speed by the local discharge ratio
(runoff varies downstream), re-solve if necessary, check flux and
propagate the new wetness. Reuse its measured sections without another
fit. For high flows widen from the centre out, extending feasible
cuts in place while bisecting the remaining depth choices. Recess a
steep spring by up to 0.8 m over 6 m away from pools. Report a flux
iteration failure separately from insufficient capacity.

Reject if any fitted flux misses by more than **9%**. Allow one further
percentage point for quadrature and storage. Independently integrate
the published lattice every 1 cm to the first bank. Across 687,679
free sections (133,211 on level lake reaches) at 1,450 L/s, maximum
error **9.0094%**, 384/163 [−132,−12]. Set `FLUX_HISTOGRAM=1` for
one-percentage-point bins. Reference and edit totals:

| Absolute relative error | Reference | Accepted edits |
|---|---:|---:|
| <1% | 374,808 | 1,339,303 |
| 1–<2% | 231,917 | 793,609 |
| 2–<5% | 76,262 | 251,090 |
| 5–<8% | 4,568 | 16,463 |
| 8–<9% | 123 | 591 |
| 9–10% | 1 | 2 |

The [release matrix](../src/terrain/hydrology/survey.rs) edits one
loaded world and authors another from scratch. Compare the entire
bed and water grid or the rejection verbatim. 5,792 comparisons,
no differences. Every successful fit preserved the reference pools;
no work-limit rejections. Rejected reference profiles cannot enter
the release pass.

| L/s | 96 | 192 | 384 | Total | With pools | Max flux error |
|---:|---:|---:|---:|---:|---:|---:|
| 50 | 344 | 527 | 577 | 1,448 | 395 | 9.0732% |
| 200 | 344 | 527 | 577 | 1,448 | 395 | 9.0114% |
| 800 | 344 | 527 | 577 | 1,448 | 395 | 8.9485% |
| 8,000 | 236 | 328 | 323 | 887 | 183 | 7.6944% |

Two fixed courses, wet vertices / peak m/s / maximum relative error:

| 384 m source | 50 L/s | 1,450 L/s | 8,000 L/s |
|---|---|---|---|
| 101 [108,112] | 1,999 / 0.111 / 7.67% | 2,039 / 2.712 / 7.53% | 2,632 / 3.969 / 4.62% |
| 63 [28,132] | 1,618 / 0.142 / 8.94% | 1,630 / 3.683 / 8.05% | 1,837 / 4.394 / 3.03% |

Per release: 2,685 sections (624 lake) and 1,098 (376 lake).
Native pool areas stayed 267 + 113 + 1 and 1,063 m². The final square
metre on seed 101 is an endpoint, not a new basin.

## Checks and cost

`spillway_survey` pins the original 1,448 accepted sites separately
from the 15 named additions and requires all other sites to refuse.
The original cohort covered 431,430,528 neighbour pairs and 2,133,982
clipped triangles. `bank_survey` varied peak,
pass, discharge and runoff: 451/960 accepted, 105,400,704 pairs and
780,893 triangles. No shoreline, stage, cut, grade, wetness, bed,
speed or width check failed.

For side S metres allow eight profiles plus one diagnostic or release
refit. Enforce **2,048 × S visits and 768 × S FIFO relaxations per
profile**, including failed profiles. The initial route is charged to
the first one. Nine such budgets alone would bound a solve at **18,432 × S
visits and 6,912 × S relaxations**.

Stop the entire solve at **6,912 × S visits or 1,408 × S relaxations**.
A new profile resets neither total. This is an empirical latency guard,
not proof that every valid river or useful rejection will fit. Take the
largest total per metre for each counter, including rejected solves,
add 25% and round up to a multiple of 64. That left 25.35% and 27.29%
above the maxima in the four sets below, respectively.

An independent review sweep of 35,878 solves on disjoint seeds found no
work-limit rejection but left only **about 10–14% headroom**. At 384 m
and 8,000 L/s, visits reached 5,980.23 per metre (86.5% of the cap) on
seed 5271, peak 8, half-pass 7, [−148,172], runoff 100 mm/day.
Relaxations reached 1,272.08 per metre (90.3%) on seed 7022, peak 6,
half-pass 11, [56,−124], runoff 20 mm/day. Neither case was in
`long_course_work`. The caps are unchanged.

Count linear passes, bank and support floods, connectivity, each
transect probe (eight slices × at most 288 probes per span), and flux
queue pops. Count popped bank stencils including rollbacks. Each
capacity target tries at most five cones, not eleven restarts. Stop
on exhaustion. No frame-thread solve.

| Set | Visits / profile | Relaxations / profile | Total visits | Total relaxations | Transect probes |
|---|---:|---:|---:|---:|---:|
| 3,072 references | 436,195 | 75,046 | 1,292,141 | 259,626 | 646,185 |
| Release matrix | 455,952 | 61,432 | 1,102,005 | 319,453 | 633,781 |
| 1,620 stress cases | 300,116 | 37,829 | 703,263 | 213,608 | 424,381 |
| 26,829 long-course cases | 725,343 | 82,308 | 2,117,470 | 424,762 | 1,244,796 |

Maxima are independent, including rejections. Over all four sets the
largest charges per metre of side were 1,888.92 / 214.35 for one
profile and 5,514.25 / 1,106.16 for an entire solve (rounded up).
Both total maxima came at 384 m, 8,000 L/s and 100 mm/day. Visits peaked
on a valid river (seed 1083, peak 12, half-pass 4, [148,−128]); 1,126,860
were transect probes. Relaxations peaked on a rejection for unconnected
sections (2490, 12, 6, [132,−100]). A smaller guard can hide the real
diagnosis: 4,096 × S visits cut off the flux error at [−152.50,48.50]
on 384/1017, peak 12, half-pass 4, source [−144,40], 1,450 L/s, 20 mm/day.

`long_course_work` ranks receiver paths by length on each flank after
the first-metre ascent check. Cross every integer peak 1–16 and half-pass
4–18 on sides 96, 192 and 384 (seeds 2000–2239), then search 768 more
384 m maps (2400–3167, peaks 8–16, half-passes 4–7). Add five fixed
regressions. At each of the 2,981 sources cross 50/1,450/8,000 L/s with
0/20/100 mm/day. Before total guards (`3d728fa`) and with these guards:
9,849 accepted, 16,980 rejected, zero work limits. Every diagnosis and
counter matched.

`stress_spills` crosses seeds 200–259 on all three sides with releases
50/1,450/8,000 and runoff 0/20/100. Vary peak 1–16 and half-pass 4–18.
861 fit and 759 rejected, none for work. Worst cold drainage plus
fit: 76.77 ms accepted (384/255, 50 L/s, no runoff) and 39.31 ms
rejected (192/221, 1,450 L/s, no runoff). These are provisional release timings on a shared Mac, not budgets.

## Scene replay against `d898f69`

The [traces](testing.md#follow-a-spillway-downstream) still replay.
Generated plans, edit replies, bed, stage, depth, wetness and discharge
are unchanged. Only current changes. Count changed vectors and report
the largest Euclidean difference in m/s. Whole grids cover all 385²
metre vertices per row.

| Scene / release | Trace probes changed | Max | Grid vertices changed | Max |
|---|---:|---:|---:|---:|
| river 1,450 | 6/9 | 0.056759 | 970 | 1.452639 |
| river 2,600 | 6/9 | 0.121600 | 1,068 | 1.583129 |
| river-lake 1,450 | 3/4 | 0.037626 | 697 | 0.745663 |

On the river these are [48,−40], [82,−76], [95.75,−76], [96,−76],
[96.25,−76] and [180,−48] at both releases. On the lake the inlet,
thread and outlet change; the bay remains still. The inlet, thread/bay
and outlet stages still round to 1.106, 0.802 and −0.298 m. Both Metal
lake captures and stats match byte for byte. Draws are 58 overhead
and 61 low (versus `0af7935`: −3 overhead, **+0 low**, 61 → 61).

Static vertex plus index bytes with shared trees: 5,764,836 dry,
5,928,208 at 1,450 L/s, 5,936,472 at 8,000 and 5,961,196 in the lake
scene. All below 7 MiB. One-metre wet pigment facets remain visible.

## Open: terminal stubs

A low, contained outlet is not necessarily a convincing body of water.
In the `0af7935` review, 517 of 1,741 rivers clamped at −0.06 m and 364
ended in a body of 15 m² or less. Reaching half-side minus 4 m can
leave a straight grid-line end: 384/2 [−172,−172], 384/27 [164,12],
192/136 [−64,44], 96/1 [−28,4]. This change does not redesign the
outlet. Those four sites still fit (wet lengths 24, 43, 33 and 52 m).
Require a true exit or a minimum basin area and shape before the
[river landform](roadmap.md#a2-streamed-river-valley-bridge--placement-controls).

## Earlier comparisons (seeds 0–63 only)

The tables below describe earlier revisions, not today's solver. A = `1ec6066`
(pre-bounds solver on the atlas), B = `660f4d4` (short-pool fallback),
C = `b0ea64d` (full routes before the bay and terminal fixes).

| Side | Build | Accepted | Rejections |
|---:|:---:|---:|---|
| 96 | A | 226 (44.1%) | setback 149, spring 71, stage 66 |
| 96 | B | 299 (58.4%) | escape 124, spring 48, cut 35, stage 5, disconnected 1 |
| 96 | C | 237 (46.3%) | escape 173, spring 48, cut 48, edge 2, pinch 3, bed 1 |
| 192 | A | 353 (68.9%) | setback 53, spring 58, stage 48 |
| 192 | B | 407 (79.5%) | escape 49, spring 23, cut 31, edge 2 |
| 192 | C | 329 (64.3%) | escape 116, spring 23, cut 36, edge 8 |
| 384 | A | 380 (74.2%) | setback 29, spring 74, stage 29 |
| 384 | B | 432 (84.4%) | escape 33, spring 25, cut 19, stage 3 |
| 384 | C | 354 (69.1%) | escape 92, spring 25, cut 4, edge 8, lake extent 28, pinch 1 |

Counts use the first reason, not the extra diagnostic for a drained cut.
With **only** the new grade ramp replaced by the old 0.90 everywhere,
C accepted 247 / 346 / 373. The gentler bank costs 10 / 17 / 19 sites
net. At 192 m, seed 36, [24,-8], 8,000 L/s without runoff, the cut
at [85,40] falls from 4.27 to 2.75 m; the surrounding 13 × 13 m
maximum falls from 4.50 to 3.72 m. Native cliffs still show exposed rock.

### Length and lakes

Length is the farthest shortest walk from the spring along shared edges
of wet metre samples, **not** the smoothed centreline arc. It can shortcut
across a lake or follow its far shore. Quantiles index the sorted accepted
sample at floor(p × count). Coverage is mean fraction of eligible drainage
links retained; the final column counts complete courses.

| Side | Build | p25 / p50 / p75 / p90 (m) | ≥200 / ≥300 m | Coverage | Full |
|---:|:---:|---|---|---:|---:|
| 96 | A | 23 / 29 / 39 / 49 | 0 / 0 | 100% | 226 |
| 96 | B | 17 / 22 / 28 / 35 | 0 / 0 | 90.3% | 240 |
| 96 | C | 23 / 27 / 34 / 43 | 0 / 0 | 100% | 237 |
| 192 | A | 51 / 79 / 115 / 156 | 1.4% / 0 | 100% | 353 |
| 192 | B | 22 / 46 / 88 / 127 | 0.7% / 0 | 79.8% | 289 |
| 192 | C | 45 / 70 / 103 / 141 | 1.2% / 0 | 100% | 329 |
| 384 | A | 100 / 167 / 249 / 346 | 40.3% / 14.5% | 100% | 380 |
| 384 | B | 25 / 84 / 171 / 254 | 20.4% / 6.3% | 74.6% | 296 |
| 384 | C | 79 / 143 / 213 / 280 | 29.9% / 8.2% | 100% | 354 |

Count distinct level reaches (millimetre stage) with submerged native
ground. Area approximates one square metre per flooded native point, not
the excavated channel. Depth is the deepest finished water there. A and B
did not model in-line lakes. Statistics below are min / median / p90 / max.

| Side | Rivers with 0 / 1 / 2 / 3 lakes | Lakes | Area (m²) | Depth (m) |
|---:|---|---:|---|---|
| 96 | 224 / 13 / 0 / 0 | 13 | 8 / 22 / 63 / 141 | 1.15 / 1.84 / 2.95 / 3.29 |
| 192 | 291 / 35 / 3 / 0 | 41 | 7 / 220 / 1,106 / 1,628 | 0.94 / 2.00 / 3.12 / 4.00 |
| 384 | 256 / 75 / 22 / 1 | 122 | 8 / 278 / 2,056 / 4,311 | 0.68 / 1.67 / 2.98 / 4.26 |

The [fixed cases](../src/terrain/hydrology/survey.rs) include 384 m seeds
101 and 103 (532 m with two lakes, 285 m with one), 96 m seed 3 (56 m)
and 192 m seed 22 (75 m at **both** releases).

### Neighbouring inputs

Each cell is maximum absolute length change in metres / maximum wet
point count change (≈ m²). Maxima are independent. Compare only pairs
where both courses fit. There were 10,455 solves per revision.

| Side | Build | 1,450 → 1,500 L/s | 20 → 21 mm/day | Move 4 m | Moves >30 m |
|---:|:---:|---:|---:|---:|---:|
| 96 | A | 2 / 4 | 0 / 0 | 42 / 118 | 4 |
| 96 | B | 3 / 7 | 0 / 0 | 43 / 201 | 12 |
| 96 | C | 2 / 6 | 0 / 0 | 27 / 119 | 0 |
| 192 | A | 2 / 6 | 0 / 1 | 200 / 778 | 61 |
| 192 | B | 105 / 315 | 0 / 0 | 210 / 787 | 273 |
| 192 | C | 2 / 8 | 0 / 1 | 200 / 1,416 | 63 |
| 384 | A | 2 / 16 | 0 / 1 | 553 / 1,908 | 105 |
| 384 | B | 4 / 14 | 0 / 1 | 568 / 2,013 | 360 |
| 384 | C | 2 / 14 | 0 / 0 | 526 / 4,353 | 86 |

All 920 C acceptances survived both flow changes. One previously rejected
192 m input became feasible at 1,500. Of 506 / 1,026 / 1,141 accepted
move pairs, compare receiver chains backwards. For **every** change above
30 m, either the outlet changed (0 / 51 / 50) or the new tributary only
rejoined downstream after a different approach (0 / 12 / 36). No shared
route was cut short. The largest length jump switches outlets on seed 37
from [168,32] to [168,28]: 5 vs 85 receivers, 26 vs 552 m. The largest
area jump is seed 44 from [160,44] to [164,44]: 4,451 vs 98 wet points.
