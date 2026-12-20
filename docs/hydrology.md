# Spillway measurements

Can a settlement rely on a river continuing past the first hollow?
An accepted river now keeps every receiver up to the [map outlet](testing.md#where-the-river-goes).
It can cost more to find a safe course, and fewer candidate sites work.

## Paired sites

Run `cargo test --locked --release --no-default-features --lib river_lengths -- --ignored --nocapture`.
Each `ROW` includes side, seed and sample index, receiver chain, fitted
arc length, wet length/area, lake metrics or rejection, plus `work`
(attempts, flood visits, relaxations). `MOVES=1` also tries small edits:
change 1 raises discharge to 1,500 L/s, 2 raises runoff to 21 mm/day,
3–6 move the source east, south, west or north. Skip the pass band.

Eight high points per seed, height ≥4 m, at least 20 m from the frame,
|x| ≥24 m, peak 14, half-pass 10, 1,450 L/s and 20 mm/day. Both ranges
have 512 paired sites per side. Before = `b0ea64d` rebased on `92e5e57`;
after = low terminals and connected bays. **1,817 → 1,741 of 3,072**.
All accepted courses reach their final receiver. No cheaper short pool.

Length is the farthest shortest walk from the spring along shared edges
of wet metre samples, **not** the smoothed centreline arc. It can shortcut
across a lake or follow its far shore. Columns give p25 / median / p75 /
p90 / max in metres; percentile index = floor(p × count).

| Side | Seeds | Accepted | Before (m) | After (m) |
|---:|:---|---:|---|---|
| 96 | 0–63 | 237 → 192 | 23 / 27 / 34 / 43 / 78 | 26 / 30 / 38 / 46 / 74 |
| 96 | 100–163 | 230 → 198 | 24 / 27 / 33 / 43 / 72 | 25 / 29 / 35 / 48 / 78 |
| 192 | 0–63 | 329 → 330 | 45 / 70 / 103 / 141 / 282 | 44 / 72 / 103 / 144 / 266 |
| 192 | 100–163 | 325 → 325 | 44 / 70 / 101 / 144 / 229 | 43 / 69 / 102 / 144 / 232 |
| 384 | 0–63 | 354 → 353 | 79 / 143 / 213 / 280 / 589 | 79 / 144 / 214 / 290 / 597 |
| 384 | 100–163 | 342 → 343 | 70 / 148 / 237 / 328 / 597 | 70 / 146 / 239 / 329 / 605 |

One primary rejection per site, before → after. Escape is sideways out
of the corridor, edge is a bank too steep to taper, extent the lake cap.
Contact combines overlapping sections, excessive lateral fall and
disconnected section, in that order. The drained-cut and outer-flank
diagnostics are additional context, not separate rejections.

| Side / first seed | Escape | Spring | Cut | Edge | Extent | Pinch | Rising bed | Contact (after only) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| 96 / 0 | 173 → 148 | 48 → 48 | 48 → 86 | 2 → 24 | 0 → 0 | 3 → 6 | 1 → 1 | 2 / 5 / 0 |
| 96 / 100 | 180 → 150 | 56 → 56 | 44 → 80 | 1 → 25 | 0 → 0 | 1 → 2 | 0 → 0 | 1 / 0 / 0 |
| 192 / 0 | 116 → 104 | 23 → 23 | 36 → 25 | 8 → 8 | 0 → 11 | 0 → 1 | 0 → 0 | 7 / 3 / 0 |
| 192 / 100 | 121 → 100 | 30 → 30 | 28 → 28 | 7 → 4 | 0 → 11 | 1 → 1 | 0 → 1 | 7 / 5 / 0 |
| 384 / 0 | 92 → 66 | 25 → 25 | 4 → 4 | 8 → 7 | 28 → 38 | 1 → 1 | 0 → 0 | 16 / 2 / 0 |
| 384 / 100 | 104 → 63 | 20 → 20 | 18 → 12 | 8 → 5 | 18 → 49 | 1 → 3 | 1 → 0 | 10 / 4 / 3 |

## Where the old checks failed

Eight-neighbour containment compared each bank with the water **already
assigned** to its neighbour. A bay wrongly assigned a lower bend could
pass while its shore was below the real lake. Connectivity to any wet
point did not rule out a lateral step either. Now a flood carries the
saddle level beyond the local section. Recheck wet neighbours against
the local course slope, walk outwards from the thread and reject any
foreign contact. See [the rules and tolerances](testing.md#where-the-river-goes).

The setback used to leave a thin rim above much lower ground. Now the
receiving stage must be at or below **all** dry terrain within 0.00001 m.
At 96 m, 390/1,024 sites still fit (38.1%). The pass and frame stay dry.

| Side / seed | Spillway | Old → new |
|---|---|---|
| 384 / 44 | [132,4], [160,44], [88,88] | Bay at x=155 fell to 0.758 m; all nine points z=134…142 now 0.911 m on each map. |
| 96 / 10 | [28,−8] | 5.80 m channel beside 4.50 m pocket → reject overlap at [27,−3]. |
| 192 / 7 | [68,48] | 309 wet points → reject overlap at [62,46]. |
| 192 / 131 | [−40,36] | 661 wet points → reject overlap at [−47,33]. |
| 384 / 33 | [64,−20] | 1,834 wet points → reject overlap at [57,−23]. |
| 384 / 123 | [−80,60] | Lower sill, 2,973 → 1,318 wet points; 438 → 468 m. |
| 384 / 128 | [64,−48] | Lake 4.794 → 3.694 m; 6,065 → 4,963 wet points. |
| 384 / 145 | [76,−56] | Lower sill, 4,412 → 1,546 wet points; 331 → 340 m. |
| 96 / 117 | [−24,4] | Terminal 6.166 m → reject: low outlet would exceed 4.5 m cut. |
| 384 / 2 | [−172,−172] | 1.503 → −0.445 m, 18 → 26 m long. |
| 384 / 27 | [164,12] | 1.660 → −0.060 m, 36 → 47 m long. |
| 192 / 136 | [−64,44] | 1.744 → −0.060 m, 27 → 35 m long. |

## Release and speed

Each cell gives wet vertices / peak current in m/s. Before, changing
release did not change the cut anywhere on an impounded course. Peaks at
8,000 L/s reached 15.49 and 15.47 m/s. Now the free reaches change size
and the design depth increases if needed to hold velocity to 5 m/s.

| 384 m seed / source | 50 L/s | 1,450 L/s | 8,000 L/s |
|---|---:|---:|---:|
| 101 / [108,112] | 1,724 / 0.133 | 1,993 / 2.808 | 2,349 / 5.000 |
| 63 / [28,132] | 1,536 / 0.133 | 1,618 / 2.803 | 1,729 / 5.000 |

Both fitted stage profiles were identical across all three releases.
Count submerged native samples on level reaches, not the excavated
channel: 267 and 113 m² at seed 101, 1,063 m² at seed 63. At 1,450 L/s
the fixed river lengths are 536 m (384/101), 285 m (384/103), 56 m
(96/3) and 75 m (192/22, also at 1,500). The [lake scene](../scenes/river-lake.jsonl)
uses seed 63.

## Checks and cost

`spillway_survey` checked 1,741 accepted maps, 522,339,072 neighbour pairs
and 2,478,943 clipped triangles. `bank_survey` varied peak, pass, discharge
and runoff: 574/960 accepted, 138,302,784 pairs and 1,053,142 triangles.
No shoreline, stage, cut, grade, wetness, bed, speed or width check failed.

For side S metres allow eight profiles plus one diagnostic, 2,048 × S
flood visits and 768 × S FIFO relaxations **across all attempts**.
Charge visits for the lake, halo, support ring, initial fill, added wet
points and connectivity walks. Count each popped bank stencil in both
relaxations, including repeats. Exhaustion rejects the edit. The inset
sweep peaked at 487,211 visits (384/107) and 182,849 relaxations (384/110),
with zero budget rejections. Neither drainage graph needs rebuilding for
a release change on the same terrain. No fit runs on the frame thread.

`benchmark_spills` (release, one Mac) times drainage plus the first fit,
then 20 repeats with the graph cached. Not a wall-clock budget.

| 384 m seed / source | Accepted | Cold ms | Warm median / p95 / max ms |
|---|---|---:|---|
| 73 / [48,−40] | Yes | 2.68 | 1.76 / 1.90 / 1.94 |
| 19 / [116,128] | No | 24.43 | 23.28 / 24.09 / 24.90 |
| 36 / [116,128] | No | 26.06 | 24.66 / 25.42 / 26.81 |
| 36 / [−52,−132] | No | 18.30 | 16.53 / 19.65 / 21.09 |
| 103 / [104,100] | Yes | 28.32 | 27.48 / 29.04 / 30.38 |
| 107 / [164,−140] | No | 42.44 | 41.16 / 42.73 / 43.30 |

Static vertex plus index bytes: 6,574,436 dry, 6,735,048 at 1,450 L/s,
6,741,792 at 8,000 L/s, 6,746,300 in the lake scene. All below 7 MiB.
The original showcase at 1,450 L/s keeps its 168 stations and 965 wet
vertices with identical bed, depth, speed and discharge there. Its replay
and spring PNG match the previous build. At 8,000 L/s the geometry grows
by 32 bytes. One-metre wet pigment facets remain visible.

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
