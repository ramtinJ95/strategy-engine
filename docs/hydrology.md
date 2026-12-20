# Spillway measurements

Can a settlement rely on a river continuing past the first hollow?
An accepted river now keeps every receiver up to the [map outlet](testing.md#where-the-river-goes).
It can cost more to find a safe course, and fewer candidate sites work.

## Paired sites

Use `cargo test --locked --release --no-default-features --lib river_lengths -- --ignored --nocapture`.
Set `MOVES=1` to emit the neighbouring inputs too. `ROW` contains
`key` (side, seed, site index, change), `path` (receiver indices),
`wet` (metres, wet points, receivers covered), fitted `course` length,
`lakes` (area, maximum depth, maximum native submergence) or `error`.
Change 0 is the base case, 1 changes release, 2 runoff, 3–6 move east,
south, west and north. Exclude moves into the protected pass band.

These are the repository's `spillway_survey` sites, not an exact replay
of an external review whose point list was unavailable. Eight points per
seed 0–63, height ≥4 m, at least 20 m from the frame, |x| ≥24 m,
peak 14, half-pass 10, 1,450 L/s and 20 mm/day. A = `1ec6066`
(pre-bounds solver on the atlas), B = `660f4d4` (short-pool fallback),
C = full routes. Same 512 inputs per side on all three builds.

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

## Length and lakes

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

## Neighbouring inputs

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

## Checks and cost

`spillway_survey` checked 920 maps, 266,491,200 neighbour pairs and
1,229,204 clipped triangles. `bank_survey` varied peak, pass, discharge
and runoff: 574/960 accepted, 138,413,952 pairs and 1,051,128 triangles.
No shoreline, stage, cut, grade, wetness, bed or width check failed.
Flat-shaded pigment and one-metre facets remain visible, especially the
steep first reach at 192 m seed 7, [56,32].

Release measurements on one Mac, not budgets. `benchmark_spills` rebuilds
drainage for cold times and reuses it for 20 warm fits. The showcase took
2.41 ms cold / 1.77 ms warm median. The slowest accepted site in the
384 m sweep (seed 36, [116,128]) reran at 39.79 / 38.84 ms, warm p95
39.34 ms. Failed attempts can be slower: seed 53 [132,92] reached 61.48 ms
warm. Full fits are slower than early truncation. No per-frame solve.

| Showcase static geometry | B (bytes) | C (bytes) |
|---|---:|---:|
| Dry | 6,574,436 | 6,574,436 |
| 1,450 L/s | 6,733,712 | 6,735,048 |
| 8,000 L/s | 6,741,080 | 6,741,760 |

The 7 MiB alarm is unchanged. The 384 m seed 101 example goes from
5,489,500 to 5,764,468 bytes (+274,968 for the longer course and lakes).
