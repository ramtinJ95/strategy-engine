use super::*;
use crate::{Command, Recipe, World};

fn recipe() -> Recipe {
    let Command::Generate { recipe } =
        serde_json::from_str(include_str!("../../../scenes/river.jsonl")).unwrap()
    else {
        unreachable!()
    };
    recipe
}

// Inspect the whole baked lattice, not just the distance cutoff. Four
// forward edges cover all undirected axial and diagonal pairs exactly once.
#[derive(Default, Debug)]
pub(super) struct Coverage {
    maps: usize,
    pairs: usize,
    faces: usize,
    max_cut: f64,
    axial: f64,
    diagonal: f64,
    damp: f64,
}

impl Coverage {
    pub(super) fn check(&mut self, river: &River, land: &crate::terrain::Field) {
        check_footprint(river, land);
        let side = usize::from(land.plan.side);
        let stride = side + 1;
        let origin = DVec2::splat(-f64::from(land.plan.half()));
        let mut bed: Vec<_> = (0..stride * stride)
            .map(|i| land.grid.vertex(i).y)
            .collect();
        let water = river.carve(origin, stride, &mut bed);
        let cut = |i| f64::from(land.grid.vertex(i).y) - f64::from(bed[i]);
        for z in 0..=side {
            for x in 0..=side {
                let i = z * stride + x;
                let a = cut(i);
                assert!((0.0..=4.5 + TOLERANCE).contains(&a));
                self.max_cut = self.max_cut.max(a);
                if x.abs_diff(side / 2) <= usize::from(land.plan.half_pass)
                    || x == 0
                    || x == side
                    || z == 0
                    || z == side
                {
                    assert_eq!(
                        (bed[i], water[i].depth.max(0.), water[i].wetness),
                        (0., 0., 0.)
                    );
                }
                let mut compare = |j: usize, diagonal: bool| {
                    let delta = (a - cut(j)).abs();
                    let distance = if diagonal {
                        std::f64::consts::SQRT_2
                    } else {
                        1.
                    };
                    let damp = f64::from((water[i].wetness - water[j].wetness).abs()) / distance;
                    self.pairs += 1;
                    self.damp = self.damp.max(damp);
                    let max = if diagonal {
                        &mut self.diagonal
                    } else {
                        &mut self.axial
                    };
                    *max = max.max(delta);
                    assert!(
                        delta <= 0.9 * distance + TOLERANCE && damp <= 0.25 + TOLERANCE,
                        "{i} -> {j}: cut {delta} damp {damp}"
                    );
                };
                if x < side {
                    compare(i + 1, false);
                }
                if z < side {
                    compare(i + stride, false);
                    if x < side {
                        compare(i + stride + 1, true);
                    }
                    if x > 0 {
                        compare(i + stride - 1, true);
                    }
                }
            }
        }
        let grid = crate::terrain::Lattice::with_water(origin, side, 0, bed, Some(water));
        // Independently query the published bed, not the proposed cuts.
        let mut low = f64::INFINITY;
        let mut last = land.height(river.path[0].at);
        for (i, s) in river.path.iter().enumerate() {
            let w = grid.water_at(s.at);
            let surface = w.surface_elevation.unwrap();
            assert!(w.depth >= 0.07 && surface <= last + TOLERANCE);
            last = surface;
            if river.lakes[i] {
                low = f64::INFINITY;
            } else {
                assert!(w.bed_elevation <= low + 0.14);
                low = low.min(w.bed_elevation);
            }
            let tangent = river.path[(i + 1).min(river.path.len() - 1)].at
                - river.path[i.saturating_sub(1)].at;
            let unit = tangent.normalize().perp();
            let span: usize = [-1., 1.]
                .into_iter()
                .map(|side| {
                    (1..=3)
                        .take_while(|&j| {
                            grid.water_at(s.at + unit * (0.15 * side * f64::from(j)))
                                .depth
                                > 0.
                        })
                        .count()
                })
                .sum();
            assert!(span >= 3, "pinch at {:?}", s.at);
        }
        self.faces += check_water_faces(&grid);
        self.maps += 1;
    }
}

fn check_water_faces(grid: &crate::terrain::Lattice) -> usize {
    let samples = grid.water.as_ref().unwrap();
    let mut faces = 0;
    for (_, triangles) in grid.patches() {
        for face in triangles {
            let wet = face.into_iter().filter(|&i| samples[i].depth > 0.);
            let Some(top) = wet
                .map(|i| f64::from(grid.vertex(i).y) + f64::from(samples[i].depth))
                .reduce(f64::max)
            else {
                continue;
            };
            let clipped = grid.water_faces(face);
            assert!(!clipped.is_empty());
            for i in face.into_iter().filter(|&i| samples[i].depth > 0.) {
                let a = grid.vertex(i).as_dvec3();
                let stage = a.y + f64::from(samples[i].depth);
                for j in face.into_iter().filter(|&j| samples[j].depth <= 0.) {
                    let b = grid.vertex(j).as_dvec3();
                    let t = f64::from(samples[i].depth) / (b.y - a.y);
                    let shore = a.lerp(b, t.min(1.));
                    assert!(
                        clipped.iter().flatten().any(|v| {
                            let error = v.as_dvec3() - shore;
                            error.with_y(0.).length() <= 0.00003
                                && (f64::from(v.y) - stage).abs() <= TOLERANCE
                        }),
                        "{a:?} -> {b:?} at {shore:?}: {clipped:?}"
                    );
                    let p = a.lerp(shore, 0.9);
                    let actual = grid
                        .water_at(DVec2::new(p.x, p.z))
                        .surface_elevation
                        .unwrap();
                    assert!(
                        (actual - stage).abs() <= TOLERANCE,
                        "{a:?} -> {b:?}: {actual} vs {stage}"
                    );
                }
            }
            for tri in clipped {
                // Affine interpolation cannot exceed the largest corner.
                assert!(tri.iter().all(|v| f64::from(v.y) <= top + TOLERANCE));
                let [a, b, c] = tri.map(|v| v.as_dvec3());
                let p = (a + b + c) / 3.;
                let reply = grid.water_at(DVec2::new(p.x, p.z));
                let y = reply.surface_elevation.unwrap_or_else(|| {
                    panic!(
                        "{p:?} {tri:?} {face:?} {:?}",
                        face.map(|i| (grid.vertex(i), samples[i].depth))
                    )
                });
                assert!(y <= top + TOLERANCE);
                // GPU mesh positions have f32 world coordinates.
                assert!((y - p.y).abs() < 0.0002, "{p:?}: {y}");
                faces += 1;
            }
        }
    }
    assert!(faces > 0);
    faces
}

#[test]
#[ignore = "release sweep over every adjacent pair on varied relief"]
fn bank_survey() {
    let mut coverage = Coverage::default();
    for side in [96, 192, 384] {
        for seed in 0..64 {
            let half_pass = [4, 8, 10, 18][seed as usize % 4];
            let peak = [1., 7., 14., 16.][seed as usize / 4 % 4];
            let relief = crate::Relief {
                side,
                seed,
                half_pass,
                peak,
            };
            let land = relief.bake().unwrap();
            let graph = relief.drainage(|p| land.height(p) as f32);
            let mut plan = recipe().hydrology.unwrap();
            let x = (i32::from(half_pass) + 15) / 4 * 4;
            plan.spillway.at = [
                if seed % 3 == 0 { -x } else { x },
                (seed as i32 % 11 - 5) * 4,
            ];
            for (release, runoff) in [(50, 0), (50, 100), (1450, 20), (8000, 0), (8000, 100)] {
                plan.spillway.release_lps = release;
                plan.runoff_mm_day = runoff;
                if let Ok(river) = graph.river(plan, seed, |p| land.height(p)) {
                    coverage.check(&river, &land);
                }
            }
        }
        println!("{side} cumulative {coverage:?}");
    }
    assert!(coverage.maps > 400);
}

#[test]
#[ignore = "release sweep of well-inset high ground"]
fn spillway_survey() {
    let mut coverage = Coverage::default();
    for side in [96, 192, 384] {
        let mut results = BTreeMap::new();
        for seed in (0..64).chain(100..164) {
            let relief = crate::Relief {
                side,
                seed,
                half_pass: 10,
                peak: 14.,
            };
            let land = relief.bake().unwrap();
            let graph = relief.drainage(|p| land.height(p) as f32);
            let candidates: Vec<_> = (0..graph.nodes.len())
                .map(|i| graph.point(i as u32))
                .filter(|p| {
                    p.abs().max_element() <= f64::from(relief.half() - 20)
                        && p.x.abs() >= 24.
                        && land.height(*p) >= 4.
                })
                .collect();
            let n = 8.min(candidates.len());
            for i in 0..n {
                let p = candidates[(i * candidates.len() + seed as usize % candidates.len()) / n];
                let mut plan = recipe().hydrology.unwrap();
                plan.spillway.at = p.as_ivec2().to_array();
                let reason = match graph.river(plan, seed, |p| land.height(p)) {
                    Ok(river) => {
                        coverage.check(&river, &land);
                        "accepted".to_string()
                    }
                    Err(error) => error.split(" near").next().unwrap().to_string(),
                };
                *results.entry(reason).or_insert(0) += 1;
            }
        }
        println!("{side}: {results:?}; cumulative {coverage:?}");
    }
}

#[test]
fn no_cycles_and_each_confluence_and_outlet_conserves_runoff() {
    let relief = recipe().highland_relief();
    let dry = relief.bake().unwrap();
    let graph = relief.drainage(|p| dry.height(p) as f32);
    let mut incoming = vec![0u32; graph.nodes.len()];
    let mut total = 0;
    let mut outflow = 0;
    let mut branches = vec![0; graph.nodes.len()];
    for (i, n) in graph.nodes.iter().enumerate() {
        let j = n.receiver as usize;
        if n.receiver == ABSENT {
            continue;
        }
        total += 16;
        if i == j {
            assert_eq!(
                graph.point(i as u32).abs().max_element(),
                f64::from(graph.half)
            );
            outflow += n.area;
        } else {
            // Strict area increase rules out a cycle even on a flat.
            assert!(graph.nodes[j].area > n.area);
            assert!(graph.nodes[j].spill_mm <= n.spill_mm);
            incoming[j] += n.area;
            branches[j] += 1;
        }
    }
    assert!(branches.into_iter().any(|b| b > 1));
    for (i, n) in graph.nodes.iter().enumerate() {
        if n.receiver != ABSENT {
            assert_eq!(n.area, 16 + incoming[i]);
        }
    }
    assert_eq!(total, outflow);
}

#[test]
fn fitted_profile_conserves_release_and_water_stays_above_the_cut() {
    let recipe = recipe();
    let relief = recipe.highland_relief();
    let h = recipe.hydrology.unwrap();
    let dry = relief.bake().unwrap();
    let graph = relief.drainage(|p| dry.height(p) as f32);
    let river = graph.river(h, recipe.seed, |p| dry.height(p)).unwrap();
    let mut changed = h;
    changed.spillway.release_lps += 1000;
    let high = graph
        .river(changed, recipe.seed, |p| dry.height(p))
        .unwrap();
    assert!(river.path.len() > 100);
    for pair in river.path.windows(2) {
        assert!(pair[0].head >= pair[1].head);
        assert!(pair[0].q <= pair[1].q);
    }
    for (a, b) in river.path.iter().zip(&high.path) {
        assert_eq!(a.at, b.at);
        assert!((b.q - a.q - 1000.).abs() < 1e-8);
    }
    let world = recipe.build().unwrap();
    let field = world.relief.as_ref().unwrap();
    let mut wet = 0;
    for i in 0..field.grid.sample_count() {
        let p = field.grid.vertex(i);
        assert!(p.y <= dry.grid.vertex(i).y);
        let sample = world.water(DVec2::new(p.x.into(), p.z.into()));
        assert!((0.0..=1.).contains(&sample.wetness));
        if let Some(y) = sample.surface_elevation {
            assert!(p.x.abs() > f32::from(relief.half_pass));
            assert!(y > sample.bed_elevation);
            wet += 1;
        }
    }
    assert!(wet > 400);
    let mut previous = f64::INFINITY;
    for s in &river.path {
        let water = world.water(s.at);
        let y = water
            .surface_elevation
            .unwrap_or_else(|| panic!("gap at {:?}", s.at));
        assert!(y <= previous + 1e-5, "{:?}: {previous} -> {y}", s.at);
        previous = y;
    }
}

#[test]
fn wet_footprint_is_connected_level_and_contained_to_the_last_bank() {
    // Include the steep spring, isolated cliff sheet and shelf cutoff
    // regressions. None of these cases may pass by rejecting the plan.
    for (side, seed, half_pass, at) in [
        (96, 1, 8, [20, 28]),
        (96, 3, 10, [24, -16]),
        (96, 12, 10, [24, -16]),
        (192, 7, 10, [56, 32]),
        (384, 1, 10, [80, -40]),
        (384, 73, 10, [48, -40]),
        (384, 74, 10, [48, -40]),
    ] {
        let relief = crate::Relief {
            side,
            seed,
            half_pass,
            peak: 14.,
        };
        let land = relief.bake().unwrap();
        let graph = relief.drainage(|p| land.height(p) as f32);
        for (release_lps, runoff_mm_day) in [(50, 0), (50, 100), (8000, 0), (8000, 100), (1450, 20)]
        {
            let plan = Hydrology {
                spillway: Spillway {
                    id: 1,
                    at,
                    release_lps,
                },
                runoff_mm_day,
            };
            let river = graph
                .river(plan, seed, |p| land.height(p))
                .unwrap_or_else(|e| panic!("{relief:?}, {plan:?}: {e}"));
            check_footprint(&river, &land);
            let cut = |x, z| {
                land.height(IVec2::new(x, z).as_dvec2()) - f64::from(river.corridor[&(z, x)].0)
            };
            if side == 96 && seed == 1 && release_lps == 50 && runoff_mm_day == 0 {
                assert!((cut(35, 40) - cut(35, 41)).abs() < 0.5);
            }
            if side == 384 && seed == 73 && release_lps == 1450 {
                assert!((cut(48, -50) - cut(48, -49)).abs() < 0.4);
            }
            if side == 192 && seed == 7 && release_lps == 8000 && runoff_mm_day == 100 {
                let damp = |x, z| river.corridor[&(z, x)].1.wetness;
                assert!(damp(58, 27) > 0.);
                assert!((damp(59, 28) - damp(58, 27)).abs() < 0.36);
            }
            if side == 96 && seed == 12 && release_lps == 1450 {
                assert!(river.corridor[&(-3, 38)].1.depth > 0.);
                assert!(river.corridor[&(-3, 41)].1.depth <= 0.);
            }
        }
    }
}

#[test]
fn carve_support_fades_on_varied_shores() {
    let mut accepted = 0;
    for seed in 0..64 {
        let relief = crate::Relief {
            side: 96,
            seed,
            half_pass: 10,
            peak: 14.,
        };
        let land = relief.bake().unwrap();
        let mut plan = recipe().hydrology.unwrap();
        plan.spillway.at = [24, -16];
        let graph = relief.drainage(|p| land.height(p) as f32);
        match graph.river(plan, seed, |p| land.height(p)) {
            Ok(river) => {
                check_footprint(&river, &land);
                accepted += 1;
            }
            Err(error) => assert!(
                error.contains("descending channel") || error.contains("outlet setback"),
                "{seed}: {error}"
            ),
        }
    }
    assert!(accepted >= 20, "only {accepted} accepted seeds");
}

// Project published vertices independently. Inverting stage would
// silently credit a crossing pair with an entire intervening hairpin.
#[derive(Clone, Copy)]
struct Projected {
    stage: f64,
    current: Vec2,
    segment: usize,
    arc: f64,
    distance: f64,
    head: f64,
    grade: f64,
}

#[derive(Debug, Default)]
struct Steps {
    across: f64,
    along: f64,
    turn: f64,
    direction_error: f64,
    speed: f32,
    cascades: usize,
    cascade_area: usize,
}

fn check_sections(path: &[Station], reaches: &HashMap<IVec2, Projected>, stats: &mut Steps) {
    let mut still = std::collections::HashSet::new();
    for (&p, a) in reaches {
        if a.current == Vec2::ZERO {
            still.insert(p);
        }
        for q in neighbours(p) {
            let Some(b) = reaches.get(&q) else { continue };
            assert!(
                a.current.as_dvec2().dot(b.current.as_dvec2()) >= -1e-6,
                "opposing current {p} -> {q}"
            );
            if a.current != Vec2::ZERO && b.current != Vec2::ZERO {
                let turn = a.current.as_dvec2().angle_to(b.current.as_dvec2()).abs();
                stats.turn = stats.turn.max(turn.to_degrees());
            }
            let drop = a.stage - b.stage;
            if drop <= 2. * TOLERANCE {
                continue;
            }
            let start = a.segment.min(b.segment);
            let end = a.segment.max(b.segment) + 1;
            let grade = path[start..=end]
                .windows(2)
                .map(|w| (w[0].head - w[1].head) / w[0].at.distance(w[1].at))
                .fold(0., f64::max);
            let span = (a.arc - b.arc).abs();
            let step = (q - p).as_dvec2();
            let r = step.length();
            assert!(span <= 2. * r + a.distance.min(3.) + b.distance.min(3.) + TOLERANCE);
            assert!(drop <= (2. * grade).clamp(0.03, 1.8) * r + 2. * TOLERANCE);
            assert!(
                drop <= a.head - b.head + 0.03 + 2. * TOLERANCE,
                "{p}->{q} step {drop}"
            );
            let along = step.dot((path[end].at - path[start].at).normalize_or_zero());
            if along.abs() > 0.05 * r {
                stats.along = stats.along.max(drop);
            } else {
                stats.across = stats.across.max(drop);
            }
            if drop > 0.03 + TOLERANCE {
                let bend = if a.distance.max(b.distance) > 2.5 {
                    1.75
                } else {
                    2.5
                };
                assert!(along > 0.05 * r);
                assert!(span <= bend * r + TOLERANCE || drop <= grade * r + 0.03 + 2. * TOLERANCE);
                assert!(drop <= span * grade + 3. * TOLERANCE);
            }
        }
    }
    for &p in reaches.keys() {
        if !still.remove(&p) {
            continue;
        }
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        let mut jump = 0f64;
        let mut grade = 0f64;
        let mut area = 0;
        let mut todo = vec![p];
        while let Some(q) = todo.pop() {
            area += 1;
            let y = reaches[&q].stage;
            lo = lo.min(y);
            hi = hi.max(y);
            for n in neighbours(q) {
                if let Some(b) = reaches.get(&n) {
                    if b.current != Vec2::ZERO {
                        jump = jump.max((b.stage - y).abs());
                        grade = grade.max(b.grade);
                    } else if (n - q).length_squared() == 1 && still.remove(&n) {
                        todo.push(n);
                    }
                }
            }
        }
        if grade <= 0.3 {
            assert!(
                (hi - lo).max(jump) <= 0.03 + TOLERANCE,
                "still pocket {p} {lo}..{hi}, contact {jump}, grade {grade}"
            );
        } else if (hi - lo).max(jump) > 0.03 + TOLERANCE {
            stats.cascades += 1;
            stats.cascade_area += area;
        }
    }
}

fn check_footprint(river: &River, land: &crate::terrain::Field) {
    let lakes = super::survey::level_components(river);
    let mut stats = Steps::default();
    let mut reaches = HashMap::new();
    let mut arc = vec![0.];
    for w in river.path.windows(2) {
        arc.push(arc.last().unwrap() + w[0].at.distance(w[1].at));
    }
    let tangent = |k: usize| {
        (river.path[(k + 1).min(river.path.len() - 1)].at - river.path[k.saturating_sub(1)].at)
            .normalize()
    };
    let outlet = river.path.last().unwrap().head;
    assert!(outlet <= 0.);
    use std::collections::HashSet;
    let source = river.path[0];
    let mut wet = HashSet::new();
    for (&(z, x), &(bed, sample)) in &river.corridor {
        let p = IVec2::new(x, z);
        let cut = land.height(p.as_dvec2()) - f64::from(bed);
        assert!(cut >= 0.);
        assert!(cut <= 4.5 + TOLERANCE);
        for q in neighbours(p) {
            let (other, damp) = river.corridor.get(&(q.y, q.x)).map_or((0., 0.), |(y, s)| {
                (land.height(q.as_dvec2()) - f64::from(*y), s.wetness)
            });
            let distance = (p - q).as_dvec2().length();
            assert!(
                (other - cut).abs() <= 0.9 * distance + TOLERANCE,
                "{p:?} -> {q:?}: {cut}, {other}"
            );
            assert!(f64::from((sample.wetness - damp).abs()) <= 0.25 * distance + TOLERANCE);
        }
        assert!(p.abs().max_element() < land.plan.half());
        if sample.depth <= 0. {
            assert!(f64::from(bed) + TOLERANCE >= outlet);
            // A neighbour outside support is uncut. For each axial
            // step the last metre of the envelope cuts at most 11 cm.
            for q in neighbours(p) {
                if !river.corridor.contains_key(&(q.y, q.x)) {
                    let bound = if (p - q).length_squared() == 1 {
                        0.11
                    } else {
                        0.23
                    };
                    assert!(cut <= bound + TOLERANCE, "cut {cut} at {p:?}");
                }
            }
            continue;
        }
        wet.insert(p);
        let surface = f64::from(bed) + f64::from(sample.depth);
        assert!(sample.current.length() < 5.);
        // Except for a proven level bay outside the channel, the
        // closest section must match exactly as on an unimpounded reach.
        let (distance, head, upstream, i, t, grade) = river
            .path
            .windows(2)
            .enumerate()
            .map(|(i, w)| {
                let delta = w[1].at - w[0].at;
                let t =
                    ((p.as_dvec2() - w[0].at).dot(delta) / delta.length_squared()).clamp(0., 1.);
                let s = w[0].between(w[1], t);
                (
                    s.at.distance(p.as_dvec2()),
                    s.head,
                    w[0].head,
                    i,
                    t,
                    (w[0].head - w[1].head) / delta.length(),
                )
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap();
        let current = sample.current;
        if current != Vec2::ZERO {
            let direction = tangent(i).lerp(tangent(i + 1), t).normalize();
            stats.speed = stats.speed.max(current.length());
            stats.direction_error = stats
                .direction_error
                .max(current.as_dvec2().angle_to(direction).abs().to_degrees());
            assert!(current.as_dvec2().dot(direction) > 0.);
            assert!(
                current.as_dvec2().angle_to(direction).abs() < 1e-6,
                "{p}: {current}, course {direction}"
            );
        } else if land.height(p.as_dvec2()) + TOLERANCE < surface {
            assert!(
                river
                    .path
                    .iter()
                    .any(|s| (s.head - surface).abs() <= TOLERANCE),
                "uncontrolled submerged native shore {p}"
            );
        }
        reaches.insert(
            p,
            Projected {
                stage: surface,
                current,
                segment: i,
                arc: arc[i] + t * (arc[i + 1] - arc[i]),
                distance,
                head,
                grade,
            },
        );
        let (head, upstream) = if distance > 3.
            && let Some(&level) = lakes.get(&p)
        {
            (level, level)
        } else {
            (head, upstream)
        };
        assert!(
            (surface - head).abs() <= TOLERANCE,
            "tilted section at {p:?}, {surface} vs {head}, {:?}, q {}",
            land.plan,
            source.q
        );
        assert!(surface <= upstream + TOLERANCE && surface <= source.head + TOLERANCE);
        for q in neighbours(p) {
            let (y, s) = river.corridor[&(q.y, q.x)];
            assert!(
                s.depth > 0. || f64::from(y) + TOLERANCE >= surface,
                "open bank at {p:?} -> {q:?}"
            );
        }
    }
    check_sections(&river.path, &reaches, &mut stats);
    if std::env::var_os("SECTION_STATS").is_some() {
        println!(
            "STEPS {} {} {} {stats:?}",
            land.plan.side,
            land.plan.seed,
            source.at.as_ivec2()
        );
    }
    assert!(wet.contains(&source.at.as_ivec2()));
    let mut queue = vec![source.at.as_ivec2()];
    while let Some(p) = queue.pop() {
        if wet.remove(&p) {
            queue.extend([p + IVec2::X, p - IVec2::X, p + IVec2::Y, p - IVec2::Y]);
        }
    }
    assert!(wet.is_empty(), "isolated water: {wet:?}");
}

#[test]
fn shoreline_facets_never_climb_towards_a_dry_corner() {
    let relief = crate::Relief {
        side: 96,
        seed: 7,
        half_pass: 10,
        peak: 14.,
    };
    let mut world = World::default();
    let mut h = recipe().hydrology.unwrap();
    h.spillway.at = [24, -24];
    h.spillway.release_lps = 8000;
    h.runoff_mm_day = 100;
    world.set_terrain(relief, Some(h)).unwrap();
    let grid = &world.relief.as_ref().unwrap().grid;
    check_water_faces(grid);
    let at = |x| grid.water_at(DVec2::new(x, -25.)).surface_elevation;
    let level = at(24.).unwrap();
    assert!(at(23.).is_none());
    assert!(at(23.9).is_some());
    for i in 1..100 {
        if let Some(y) = at(23. + f64::from(i) / 100.) {
            assert!(y <= level + TOLERANCE);
        }
    }
}

#[test]
fn local_grit_does_not_disqualify_a_descending_spillway() {
    let relief = crate::Relief {
        side: 96,
        seed: 51,
        half_pass: 10,
        peak: 14.,
    };
    let land = relief.bake().unwrap();
    let graph = relief.drainage(|p| land.height(p) as f32);
    let mut h = recipe().hydrology.unwrap();
    h.spillway.at = [24, -16];
    let river = graph.river(h, 51, |p| land.height(p)).unwrap();
    assert!(land.height(river.path[1].at) > land.height(river.path[0].at));
    check_footprint(&river, &land);
}

#[test]
fn reject_a_spring_that_would_have_to_run_uphill() {
    let mut recipe = recipe();
    recipe.side = 96;
    recipe.trees = 0;
    recipe.rocks = 0;
    recipe.seed = 0;
    recipe.hydrology.as_mut().unwrap().spillway.at = [28, 0];
    assert!(recipe.build().unwrap_err().contains("descending channel"));
}

#[test]
fn tree_edits_share_the_exact_grid_and_preserve_the_pass() {
    let mut session = crate::Session {
        world: recipe().build().unwrap(),
        ..Default::default()
    };
    let before = session.world.clone();
    let mut site = session.world.sites["tree1"].plan.clone();
    site.center = DVec2::new(-203., -20.);
    let id = String::from("tree1");
    for edit in [
        Command::Site {
            id: id.clone(),
            site,
        },
        Command::Vary {
            id: id.clone(),
            seed: 511,
        },
        Command::Remove { id },
    ] {
        session.execute(edit).unwrap();
        assert_eq!(before.roads, session.world.roads);
        let grid = |w: &World| w.relief.as_ref().unwrap().grid.clone();
        assert!(std::sync::Arc::ptr_eq(
            &grid(&before),
            &grid(&session.world)
        ));
    }
}

#[cfg(not(debug_assertions))]
#[test]
#[ignore = "384 m resident field timing"]
fn benchmark_hydrology() {
    use std::{hint::black_box, time::Instant};
    let recipe = recipe();
    let relief = recipe.highland_relief();
    let mut measurements = [vec![], vec![], vec![]];
    for run in 0..25 {
        let now = Instant::now();
        let base = relief.bake().unwrap();
        let built = now.elapsed();
        let graph = relief.drainage(|p| base.height(p) as f32);
        let solved = now.elapsed();
        let river = graph
            .river(recipe.hydrology.unwrap(), recipe.seed, |p| base.height(p))
            .unwrap();
        let mut heights: Vec<_> = (0..base.grid.sample_count())
            .map(|i| base.grid.vertex(i).y)
            .collect();
        let water = river.carve(DVec2::splat(-192.), 385, &mut heights);
        black_box(crate::terrain::Lattice::with_water(
            DVec2::splat(-192.),
            384,
            0,
            heights,
            Some(water),
        ));
        let carved = now.elapsed();
        if run >= 5 {
            for (bucket, time) in
                measurements
                    .iter_mut()
                    .zip([built, solved - built, carved - solved])
            {
                bucket.push(time);
            }
        }
    }
    for (name, mut m) in ["landform", "solve", "profile, carve, bounds"]
        .into_iter()
        .zip(measurements)
    {
        m.sort_unstable();
        eprintln!("{name}: p50 {:?}, p95 {:?}", m[9], m[18]);
    }
}
