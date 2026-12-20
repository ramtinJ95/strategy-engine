# Spillway measurements

Can a settlement rely on a river continuing past the first hollow?
An accepted river now keeps every receiver up to the [map outlet](testing.md#where-the-river-goes).
It can cost more to find a safe course, and fewer candidate sites work.

## Paired sites

Run `cargo test --locked --release --no-default-features --lib river_lengths -- --ignored --nocapture`.
Each `ROW` gives side, seed, site, edit index, source, receiver chain,
fit work, then either a rejection or arc, wet length/area and lake metrics.
`MOVES=1` adds edits: 1 raises discharge to 1,500 L/s, 2 raises runoff
to 21 mm/day and 3–6 move the source east, south, west or north. Skip
the pass band. The tables here use edit 0.

Eight high points per seed, height ≥4 m, at least 20 m from the frame,
|x| ≥24 m, peak 14, half-pass 10, 1,450 L/s and 20 mm/day. Both ranges
have 512 paired sites per side. Compare `b0ea64d` → `0af7935` → this
fit: **1,817 → 1,741 → 1,563 of 3,072**. All accepted courses reach
their final receiver. No cheaper short pool.

Length is the farthest shortest walk from the spring along shared edges
of wet metre samples, **not** the smoothed centreline arc. It can shortcut
across a lake or follow its far shore. Columns give p25 / median / p75 /
p90 / max in metres; percentile index = floor(p × count).

| Side | Seeds | Accepted | `0af7935` (m) | Now (m) |
|---:|:---|---:|---|---|
| 96 | 0–63 | 237 → 192 → 183 | 26 / 30 / 38 / 46 / 74 | 25 / 29 / 34 / 44 / 59 |
| 96 | 100–163 | 230 → 198 → 186 | 25 / 29 / 35 / 48 / 78 | 24 / 28 / 34 / 45 / 72 |
| 192 | 0–63 | 329 → 330 → 283 | 44 / 72 / 103 / 144 / 266 | 44 / 69 / 99 / 133 / 258 |
| 192 | 100–163 | 325 → 325 → 285 | 43 / 69 / 102 / 144 / 232 | 42 / 66 / 102 / 138 / 232 |
| 384 | 0–63 | 354 → 353 → 317 | 79 / 144 / 214 / 290 / 597 | 78 / 138 / 211 / 275 / 595 |
| 384 | 100–163 | 342 → 343 → 309 | 70 / 146 / 239 / 329 / 605 | 69 / 141 / 229 / 329 / 593 |

One primary rejection per site. Taper = within 3 m of the map frame / interior. Contact =
overlap / cross-fall / unconnected sections / disconnected water / still
step. Flow includes both inadequate area and unsuccessful joint fits.
The extra drained-cut and outer-flank diagnostics do not count twice.
The support ring is not the frame: it can run out in the middle of
a map. If the required cut instead puts dry ground below the terminal
stage, report that constraint before blaming the taper.

| Side / first seed | Escape | Spring | Cut | Taper | Extent | Disconnected bank | Rising bed | Contact | Flow |
|---|---:|---:|---:|---|---:|---:|---:|---|---:|
| 96 / 0 | 140 | 48 | 95 | 15 / 6 | 0 | 1 | 2 | 2 / 1 / 15 / 1 / 0 | 3 |
| 96 / 100 | 129 | 56 | 97 | 13 / 9 | 0 | 1 | 1 | 1 / 0 / 13 / 0 / 0 | 6 |
| 192 / 0 | 92 | 23 | 30 | 0 / 6 | 13 | 2 | 1 | 4 / 7 / 37 / 0 / 0 | 14 |
| 192 / 100 | 92 | 30 | 25 | 0 / 3 | 14 | 1 | 0 | 7 / 5 / 34 / 1 / 2 | 13 |
| 384 / 0 | 59 | 25 | 3 | 0 / 7 | 44 | 2 | 0 | 18 / 6 / 23 / 1 / 0 | 7 |
| 384 / 100 | 50 | 20 | 7 | 0 / 6 | 58 | 1 | 1 | 16 / 6 / 28 / 2 / 0 | 8 |

## Which hollows fill?

A submerged station **or** submerged metre sample within 2 m of a
flat segment marks its entire equal-head run before excavation. Use the
same mask for sizing, filling, thalweg and finished-bed checks. Reject
new or missing submerged flats after widening. The old centreline-only
mask missed off-axis lakes. Separately, a 2.3 m spill-depth gate tried
to predict which hollows would survive a deep channel cut. That was a
poor proxy for whether a lake could fit. Now try both lake profiles
(1.40, 1.85 m) before draining. Only the last-resort cut on attempt
eight still uses that distinction (3.5 rather than 2.5 m). Eleven
accepted sites needed the deeper final cut.

For **all three builds**, independently seed the wet vertices at each
flat reach, walk shared edges through published bed + depth within
0.00001 m of its head, and count distinct levels over submerged native
ground. Count one m² per such sample, excluding the excavated thread
where native ground was above water. No solver flags or eight-way jumps.
The current survey compares the entire coordinate → controlling head
map and every station flag against this detector. Zero disagreements.

| Side | Revision | Accepted | With lakes | Lakes | Submerged m² |
|---:|---|---:|---:|---:|---:|
| 96 | `b0ea64d` | 467 | 28 | 28 | 644 |
| 96 | `0af7935` | 390 | 17 | 17 | 313 |
| 96 | Now | 369 | 18 | 18 | 269 |
| 192 | `b0ea64d` | 654 | 122 | 133 | 29,096 |
| 192 | `0af7935` | 655 | 104 | 111 | 23,261 |
| 192 | Now | 568 | 120 | 127 | 27,184 |
| 384 | `b0ea64d` | 696 | 224 | 310 | 209,937 |
| 384 | `0af7935` | 696 | 206 | 283 | 221,247 |
| 384 | Now | 626 | 247 | 320 | 235,921 |

Choose the reference course at 1,450 L/s with the requested runoff,
then refit for the actual release. Do not move a single flooded native
coordinate or change its controlling head. Only a lake-free reference
can fall back to another lake-free cut. Of 385 lake maps, 362 kept
exactly the same lakes at 50 L/s and 194 at 8,000; 23 and 191 edits
respectively failed explicitly. No silent loss or lift. The excavated
thread can deepen under an unchanged lake surface.

| Side / seed | Source | Current result |
|---|---|---|
| 384 / 124 | [−116,0] | 2,999 m²; [−86,−143] stays at 1.089 m at all three releases. |
| 384 / 145 | [76,−56] | 3,234 + 308 + 2 m²; [173,−50] stays at 2.354965 m at all three. |
| 384 / 142, 108 | [68,140], [−156,96] | 5,042 and 1,948 m²; 50 fits, 8,000 rejects unconnected sections at [65,138] and [−174,48]. |
| 384 / 147 | [−152,4] | Channel, attempt 3. First lake lacks capacity at [−148,−20], second needs >4.5 m cut at [−148,−21]. |
| 384 / 10 | [−40,88] | 1,887 m², attempt 1. |
| 192 / 58 | [−32,36] | 743 m², attempt 2. |
| 384 / 124 | [72,−28] | 657 m², attempt 1. |
| 192 / 131 | [−40,36] | 429 m², attempt 2. All six former channel profiles still reject overlap. |
| 384 / 44 | [132,4], [160,44], [88,88] | All nine points x=155, z=134…142 still 0.911 m on each map. |
| 96 / 10, 192 / 7, 384 / 33 | [28,−8], [68,48], [64,−20] | Reject overlap at [30,−7], [64,48], [57,−23]. |
| 384 / 123, 128 | [−80,60], [64,−48] | 2,009 and 4,995 wet points; lengths 440 and 201 m. |
| 96 / 117 | [−24,4] | Reject: low outlet would exceed 4.5 m cut. |

## Where a rapid is allowed

A wet pair (diagonals included) touching still water may differ by at
most 3 cm. Each four-connected still component must also fit in a 3 cm
band. For a larger drop both vertices must carry current. For edge length
r, displacement projected downstream along the intervening course chord
must exceed 0.05r. Limit the drop to the maximum grade on that connected
reach times the arc between the projections, plus 0.00001 m. When the
arc exceeds 2.5r (1.75r if either point is >2.5 m off the thread), also
limit the drop to grade × r + 0.03 m. Keep the prior per-metre limit
clamp(2 × grade, 0.03, 1.8) and reject remote or borrowed contacts.

The oracle inverts the descending profile at **published** heads, then
projects onto the intervening reaches, not whichever bend is closest.
It also floods zero-current components separately. With just the new
step and still-water checks disabled, 392 / 630 / 674 sites fit; with
them, 369 / 568 / 626. Net cost: 133 sites.

| Side / seed | Source | Former cliff or pocket |
|---|---|---|
| 192 / 131 | [−68,−60] | [−74,−60] and [−75,−60] dry. |
| 192 / 51 | [48,68] | [30,90] and [30,91] dry. |
| 192 / 41 | [76,−40] | Reject unconnected sections at [81,−40]. |
| 192 / 124 | [−32,60] | [−36,57] → [−37,57] flowing rapid, 2.551 → 1.826 m. |
| 96 / 120 | [28,−24] | [29,−30] → [30,−31] flowing diagonal, 4.418 → 2.827 m. |
| 96 / 138 | [−24,−16] | Reject corridor taper at [−34,−17]; no tilted pocket published. |

## Release and speed

A design parabola is not a measurement. After the bank relaxations,
integrate depth × downstream current over the actual clipped facets.
Use the normal to the interpolated central-difference tangent at eight
positions per span (including its start), every 6.25 cm outwards to
dry ground or 9 m on each side. Also check every crossed triangle
edge. A transect at 192/36 [44,−40] can jump a thin dry ridge between
midpoints and incorrectly count a second arm of the river. That misses
the local flow by 65%. In a lake the moving thread carries
the same through-flow, not the whole bay. Exclude the receiving shelf
within 6 m of the last receiver: it absorbs the current, tapering to zero
2 m past the end. This is not a transient continuity model.

Each transect gives a linear constraint on shared vertex velocities.
Iterate those constraints together inside the 5 m/s speed limit, then
reject if **any** flux misses its target by more than 9%. Allow another
percentage point for quadrature and f32 storage. Independently sample
`water` every 1 cm on the same sections: 751,118 sections on all 1,563
accepted maps (147,585 lake), maximum error 9.5341%. A coarser 2 cm
probe can itself miss dry gaps at 384/31 and 384/128; 1 cm and 2 mm
probes agree there. On the two fixed courses each
cell is wet vertices / peak m/s / maximum relative error.

| 384 m source | 50 L/s | 1,450 L/s | 8,000 L/s |
|---|---|---|---|
| 101 [108,112] | 1,999 / 0.104 / 7.60% | 2,039 / 2.865 / 7.26% | 2,632 / 3.848 / 4.84% |
| 63 [28,132] | 1,618 / 0.123 / 7.94% | 1,630 / 3.231 / 7.90% | 1,837 / 4.573 / 3.52% |

Per release: 2,685 sections (624 lake) and 1,098 (376 lake). Native
lake areas stayed 267 + 113 and 1,063 m². At 1,450 L/s lengths are
534 m (384/101), 285 m (384/103), 56 m (96/3) and 75 m (192/22, also
at 1,500). The old spring areas at 8,000 L/s were only 0.444 and
0.377 m²: at 5 m/s both fall far short of 8 m³/s. The fitter now
widens/deepens from the centre out, rolling back cuts that break bank
limits; a steep spring above 4,450 L/s may recess by up to 0.8 m over
6 m away from lakes. A failed fit rejects rather than reporting a
clamped velocity.

## Checks and cost

`spillway_survey` checked 1,563 accepted maps, 467,357,376 neighbour pairs
and 2,336,968 clipped triangles. `bank_survey` varied peak, pass, discharge
and runoff: 496/960 accepted, 119,911,488 pairs and 933,449 triangles.
No shoreline, stage, cut, grade, wetness, bed, speed or width check failed.

For side S metres allow eight profiles plus one diagnostic or release
refit, 2,048 × S visits and 768 × S FIFO relaxations **across all attempts**.
Charge station passes (including rim search, sections and profile),
bank verification, lake and support floods, connectivity and flux queue
visits. Bound the scratch window and transect stencil per station.
Count popped bank stencils including repeats and rolled-back capacity
trials. Exhaustion rejects the edit. The inset sweep peaked at 741,161
visits and 259,785 relaxations (both 384/33 [−116,16]), with no budget
rejections. Even 384/113 [124,−36], rejected before any relaxation,
charged 98,104 visits. Neither drainage graph needs rebuilding for a
release change on the same terrain. No fit runs on the frame thread.

`benchmark_spills` (release, one Mac under parallel test load) times drainage plus the first fit,
then 20 repeats with the graph cached. Not a wall-clock budget.

| 384 m seed / source | Accepted | Cold ms | Warm median / p95 / max ms |
|---|---|---:|---|
| 73 / [48,−40] | Yes | 15.81 | 12.27 / 12.68 / 12.69 |
| 19 / [116,128] | No | 41.36 | 40.76 / 43.95 / 44.74 |
| 36 / [116,128] | No | 43.06 | 46.28 / 73.13 / 102.67 |
| 36 / [−52,−132] | No | 23.28 | 23.15 / 24.07 / 24.08 |
| 103 / [104,100] | Yes | 48.32 | 49.89 / 50.47 / 50.56 |
| 107 / [164,−140] | No | 72.00 | 68.82 / 71.22 / 73.30 |

Static vertex plus index bytes with shared trees: 5,764,836 dry,
5,928,208 at 1,450 L/s, 5,936,472 at 8,000 and 5,961,196 in the lake
scene. All below 7 MiB. One-metre wet pigment facets remain visible.

## Scene replay against `0af7935`

Scene and trace files, generated plans and edit replies are unchanged.
Below: new minus old, current [east,south] in m/s, bed in m, rounded to
six decimals. Depth delta = stage delta minus bed delta. Stage changes
are roundoff only: +2.98e−8 m at the 2,600 spring, −1.11e−16 m below
the lake. No other water fields changed, including the dry and bay probes.

| Trace point | 1,450: current; bed | 2,600: current; bed |
|---|---|---|
| [48,−40] | [−0.698759,−0.698759]; −0.185901 | [+0.206236,+0.206236]; −0.456401 |
| [82,−76] | [+0.854909,+0.089986]; 0 | [+0.911308,+0.142585]; 0 |
| [95.75,−76] | [+0.504026,−0.389484]; 0 | [+0.587163,−0.453694]; 0 |
| [96,−76] | [+0.500338,−0.385529]; 0 | [+0.578345,−0.445455]; 0 |
| [96.25,−76] | [+0.459923,−0.353555]; 0 | [+0.557096,−0.427913]; 0 |
| [180,−48] | [+0.045984,+0.032180]; 0 | [+0.080076,+0.056037]; 0 |
| Lake [60.5,106.61] | [+1.126375,+0.139492]; −0.004565 | — |
| Lake [91.5,123.5] | [+0.328158,+0.328158]; 0 | — |
| Lake [95.92,164.5] | [+0.083631,+0.712413]; −0.011681 | — |

The old 384/73 spring at 1,450 L/s had 0.208 m² of section, enough
for only 1,040 L/s at 5 m/s. The same centre-out capacity allowance on
the metre grid also deepens the two shallow runs beside the lake; it
does not minimize excavation. The lake PNGs differ. On Metal, capture
stats changed as follows (overhead / low); this comparison also includes
the tree packing from main.

| Field | Delta |
|---|---:|
| draw_calls / bind_group_sets | −3 / +2 in both |
| triangles | +3,646 / +4,518 |
| last_static.uploaded | +20 in both |
| last_static.camera | +446 / −118 |
| last_static.shadow | +3,200 / +4,636 |
| last_upload.terrain_bytes | +1,184 in both |
| last_upload.site_bytes / site_pages | −786,288 / −12 in both |
| scene_vertex_bytes / scene_index_bytes | −421,600 / −363,504 in both |
| estimated_renderer_bytes | −771,792 in both |

## Open: terminal stubs

A low, contained outlet is not necessarily a convincing body of water.
In the `0af7935` review, 517 of 1,741 rivers clamped at −0.06 m and 364
ended in a body of 15 m² or less. Reaching half-side minus 4 m can
leave a straight grid-line end: 384/2 [−172,−172], 384/27 [164,12],
192/136 [−64,44], 96/1 [−28,4]. This change does not redesign the
outlet. Those four sites still fit (wet lengths 24, 43, 33 and 52 m).
Require a true exit or a minimum basin area and shape before the
[Phase 3 landform](roadmap.md#3-terrain-water-and-navigation).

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
