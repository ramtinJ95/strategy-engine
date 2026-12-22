use super::*;
use crate::{Command, Recipe, World};
use std::collections::HashSet;

// Field::height returns zero beyond the frame. Solver probes must stay
// on the baked lattice, even without Lattice's debug assertions.
pub(super) fn lattice_height(land: &crate::terrain::Field) -> impl Fn(DVec2) -> f64 + Copy + '_ {
    let half = f64::from(land.plan.half());
    move |p| {
        assert!(
            p.x.abs() <= half && p.y.abs() <= half,
            "{:?}: outside lattice at {p}",
            land.plan
        );
        land.grid.height(p)
    }
}

#[test]
fn lattice_height_checks_both_axes_before_sampling() {
    let land = crate::Relief {
        age: 0.,
        side: 96,
        seed: 12,
        peak: 14.,
        half_pass: 10,
    }
    .bake()
    .unwrap();
    let height = lattice_height(&land);
    // The closed 96 m frame includes the zero-height corners. A max
    // reduction can silently discard a NaN when the other axis is valid.
    for sign in [-1., 1.] {
        assert_eq!(height(DVec2::new(sign * 48., -sign * 48.)), 0.);
    }
    for p in [
        DVec2::new(f64::NAN, 0.),
        DVec2::new(0., f64::NAN),
        DVec2::new(48_f64.next_up(), 0.),
        DVec2::new(0., (-48_f64).next_down()),
    ] {
        // A debug-only panic in the grid itself is not this guard.
        let err = std::panic::catch_unwind(|| height(p)).expect_err("invalid lattice probe");
        assert!(
            err.downcast_ref::<String>()
                .is_some_and(|s| s.contains("outside lattice at")),
            "{p}"
        );
    }
}

fn recipe() -> Recipe {
    let Command::Generate { recipe } =
        serde_json::from_str(include_str!("../../../scenes/river.jsonl")).unwrap()
    else {
        unreachable!()
    };
    recipe
}

#[test]
fn riverside_faces_the_wheel_toward_moving_calm_water_without_recutting_it() {
    use glam::Vec3Swizzles;
    for seed in [45, 73] {
        let input = Recipe {
            seed,
            homes: 4,
            crossing: None,
            terrace: None,
            walls: Default::default(),
            trees: 0,
            rocks: 0,
            ..recipe()
        };
        let pass = Recipe {
            siting: crate::Siting::Pass,
            ..input
        }
        .build()
        .unwrap();
        let bank = Recipe {
            siting: crate::Siting::Riverside,
            ..input
        }
        .build()
        .unwrap();
        let mill = &bank.sites["plot2"];
        let wet = mill.body().center + 7. * mill.wheel_end().unwrap().xz().as_dvec2();
        assert!(bank.water(wet).current.length() > 0.);
        let at = wet.as_ivec2();
        let reach = bank
            .calm_reach((at - 5).to_array(), (at + 5).to_array())
            .unwrap();
        assert!(reach.max_grade <= 0.15 && reach.wet_samples >= 12);
        let original = &pass.relief.as_ref().unwrap().grid;
        let graded = &bank.relief.as_ref().unwrap().grid;
        // The mill's race joins the river; the river keeps its own water.
        let graded_water = graded.water.as_ref().unwrap();
        for (i, sample) in original.water.as_ref().unwrap().iter().enumerate() {
            if sample.depth > 0. {
                assert_eq!(original.vertex(i), graded.vertex(i));
                assert_eq!(*sample, graded_water[i]);
            }
        }
    }
}

// Inspect the whole baked lattice, not just the distance cutoff. Four
// forward edges cover all undirected axial and diagonal pairs exactly once.
#[derive(Default, Debug)]
pub(super) struct Coverage {
    maps: usize,
    boundary: usize,
    receded: usize,
    pairs: usize,
    faces: usize,
    max_cut: f64,
    axial: f64,
    diagonal: f64,
    damp: f64,
}

impl Coverage {
    pub(super) fn check(&mut self, river: &River, land: &crate::terrain::Field) {
        let height = lattice_height(land);
        let stats = check_footprint(river, land);
        self.boundary += stats.boundary;
        self.receded += stats.receded;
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
                if water[i].depth <= 0. {
                    assert_eq!(water[i].current, Vec2::ZERO, "dry vertex {i}");
                }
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
        let mut last = height(river.path[0].at);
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
    for (_, triangles) in grid.patches(&[]) {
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
                age: 0.,
                side,
                seed,
                half_pass,
                peak,
            };
            let land = relief.bake().unwrap();
            let height = lattice_height(&land);
            let graph = relief.drainage(|p| height(p) as f32);
            let mut plan = recipe().hydrology.unwrap();
            let x = (i32::from(half_pass) + 15) / 4 * 4;
            plan.spillway.at = [
                if seed % 3 == 0 { -x } else { x },
                (seed as i32 % 11 - 5) * 4,
            ];
            for (release, runoff) in [(50, 0), (50, 100), (1450, 20), (8000, 0), (8000, 100)] {
                plan.spillway.release_lps = release;
                plan.water = WaterInput::Runoff(runoff);
                if let Ok(river) = graph.river(plan, seed, height) {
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
    // c3491c3: one byte per seed (0..64 then 100..164), low bit first
    // in sites() order. Totals alone would miss a swap of two springs.
    const ORIGINAL: [[u8; 128]; 3] = [
        // 96 m
        [
            0x82, 0x3e, 0x01, 0x5d, 0xc0, 0x0d, 0xc3, 0x06, 0xb1, 0x13, 0x20, 0x80, 0x10, 0xab,
            0x10, 0x44, 0x0f, 0x3e, 0x02, 0x85, 0x40, 0x03, 0x40, 0x66, 0x01, 0x80, 0x70, 0x00,
            0x41, 0x70, 0xd0, 0x75, 0xc8, 0xb2, 0x03, 0x4f, 0x0f, 0x0c, 0x41, 0x45, 0x10, 0xc4,
            0x00, 0x6c, 0x22, 0x70, 0x3d, 0xa0, 0x1c, 0x04, 0x23, 0xc1, 0x82, 0x08, 0x3a, 0xed,
            0x0e, 0x8d, 0x7c, 0xae, 0x58, 0x01, 0x84, 0x31, 0x00, 0x88, 0xd6, 0x10, 0x06, 0x01,
            0xe0, 0x9c, 0x22, 0xc0, 0x88, 0xa2, 0xfd, 0x2b, 0x9c, 0xc0, 0x50, 0x40, 0xc5, 0x95,
            0x82, 0x02, 0x76, 0x61, 0xad, 0x00, 0x28, 0x10, 0x66, 0x20, 0x20, 0xc1, 0x13, 0x36,
            0x52, 0x29, 0x82, 0x23, 0x04, 0x24, 0x72, 0x40, 0xc6, 0x04, 0x03, 0x20, 0x83, 0xc1,
            0x6b, 0x8e, 0x87, 0x02, 0xa0, 0x2b, 0x80, 0x08, 0x84, 0x11, 0x89, 0xd9, 0x09, 0x8c,
            0xb0, 0x55,
        ],
        // 192 m
        [
            0x01, 0x3f, 0x2f, 0x5f, 0x37, 0x40, 0x96, 0x31, 0xcd, 0xa3, 0x45, 0xbc, 0x3d, 0x04,
            0x66, 0x26, 0x72, 0x4f, 0xc5, 0x6b, 0x23, 0x0a, 0x70, 0xaa, 0x3c, 0x87, 0xa2, 0xc7,
            0xae, 0x6c, 0x30, 0xe7, 0x9b, 0x12, 0x86, 0xa6, 0xee, 0x6f, 0x15, 0x6b, 0x42, 0x79,
            0x6f, 0xf6, 0xab, 0x71, 0x5d, 0x2f, 0x2d, 0xf0, 0x54, 0xf5, 0x22, 0xee, 0x26, 0x18,
            0x98, 0x87, 0xe3, 0xf5, 0x25, 0xfe, 0x99, 0xd5, 0xdc, 0xb3, 0xdc, 0xfb, 0xba, 0x3e,
            0xa9, 0xe6, 0xe3, 0xb2, 0x6d, 0x84, 0x02, 0x6f, 0xe3, 0x7c, 0xe4, 0xfb, 0x71, 0xd9,
            0x88, 0xad, 0x88, 0x0d, 0xe6, 0x1b, 0xd7, 0x9c, 0x20, 0xfe, 0x99, 0x72, 0x65, 0x80,
            0x08, 0xe9, 0xc9, 0xf0, 0x1f, 0xef, 0xdb, 0x54, 0x19, 0x3c, 0x17, 0x2c, 0xa8, 0xe3,
            0x8d, 0xa1, 0x75, 0x2d, 0x8b, 0xf0, 0xa7, 0x19, 0xf3, 0xaa, 0xf1, 0x5d, 0x1a, 0xa1,
            0x21, 0x02,
        ],
        // 384 m
        [
            0xcb, 0xdf, 0xe1, 0xe1, 0xa4, 0xf8, 0xcb, 0x3c, 0x7d, 0xbf, 0x6b, 0x4b, 0x86, 0x49,
            0x5d, 0xd7, 0x20, 0x61, 0x1d, 0x0e, 0xf9, 0x37, 0x03, 0xc2, 0xf5, 0xe6, 0xbd, 0x3c,
            0x4b, 0x26, 0x9b, 0x77, 0x8e, 0xe5, 0x6f, 0x96, 0x25, 0xab, 0xcf, 0xb5, 0x6f, 0x8f,
            0xef, 0x27, 0x72, 0xbf, 0xdb, 0x04, 0xe8, 0x2b, 0xff, 0x7b, 0x21, 0x80, 0xee, 0x43,
            0x72, 0x83, 0x7d, 0xe1, 0xb7, 0x80, 0x9f, 0xe7, 0x5b, 0xdb, 0xfd, 0x7b, 0xc7, 0x95,
            0x4a, 0x38, 0xec, 0x8d, 0x7b, 0x2d, 0x86, 0xb0, 0x81, 0x71, 0xd1, 0x17, 0xd7, 0xf3,
            0x03, 0xd3, 0xbe, 0x26, 0xd9, 0xdf, 0xd1, 0xf7, 0x1b, 0x87, 0xe3, 0x56, 0x4b, 0x24,
            0x59, 0x4e, 0x25, 0xa4, 0x49, 0xd7, 0xb1, 0xf3, 0xa3, 0x92, 0x8c, 0xcb, 0xbb, 0x3b,
            0x67, 0x4f, 0x9e, 0x18, 0xbd, 0x7d, 0xe1, 0xe7, 0x8f, 0xbc, 0x87, 0x5b, 0xf5, 0x2a,
            0xf1, 0xd4,
        ],
    ];
    let mut reclaimed = HashSet::from([
        (96, 125, [28, -16]),
        (192, 9, [40, 48]),
        (192, 20, [68, -4]),
        (192, 38, [72, 40]),
        (192, 54, [-56, 0]),
        (192, 102, [-72, 20]),
        (384, 32, [116, 32]),
        (384, 43, [64, 20]),
        (384, 45, [28, 88]),
        (384, 62, [-48, 96]),
        (384, 100, [-28, 132]),
        (384, 111, [-136, 144]),
        (384, 124, [-52, 28]),
        (384, 127, [88, -64]),
        (384, 163, [-32, -172]),
    ]);
    let mut coverage = Coverage::default();
    let mut additions = Coverage::default();
    let mut total = 0;
    for (side, original) in [96, 192, 384].into_iter().zip(ORIGINAL) {
        let mut results = BTreeMap::new();
        for (seed, mask) in (0..64).chain(100..164).zip(original) {
            let relief = crate::Relief {
                age: 0.,
                side,
                seed,
                half_pass: 10,
                peak: 14.,
            };
            let land = relief.bake().unwrap();
            let height = lattice_height(&land);
            let graph = relief.drainage(|p| height(p) as f32);
            for (i, p) in super::survey::sites(&graph, &land).enumerate() {
                total += 1;
                let mut plan = recipe().hydrology.unwrap();
                plan.spillway.at = p.to_array();
                let prior = mask & (1 << i) != 0;
                let new = reclaimed.remove(&(side, seed, p.to_array()));
                assert!(!(prior && new));
                let fit = graph.river(plan, seed, height);
                assert_eq!(fit.is_ok(), prior || new, "{side}/{seed} {p}");
                let reason = match fit {
                    Ok(river) => {
                        if new {
                            assert!(river.footprint(&height).is_empty(), "{side}/{seed} {p}");
                            additions.check(&river, &land);
                        } else {
                            coverage.check(&river, &land);
                        }
                        "accepted".to_string()
                    }
                    Err(error) => error.split(" near").next().unwrap().to_string(),
                };
                *results.entry(reason).or_insert(0) += 1;
            }
        }
        println!("{side}: {results:?}; cumulative {coverage:?}; new {additions:?}");
    }
    assert!(reclaimed.is_empty(), "{reclaimed:?}");
    assert_eq!(total, 3072);
    assert_eq!(additions.maps, 15);
    assert_eq!(coverage.maps + additions.maps, 1463);
    assert_eq!(coverage.maps, 1448);
    assert_eq!((coverage.boundary, coverage.receded), (78, 1));
}

#[test]
fn rain_soaks_into_old_soil_and_legacy_runoff_is_unchanged() {
    // A legacy plan stays direct runoff, on the wire and in the water.
    let legacy = r#"{"spillway":{"id":1,"at":[48,-40],"release_lps":1450},"runoff_mm_day":40}"#;
    let plan: Hydrology = serde_json::from_str(legacy).unwrap();
    assert_eq!(plan.water, WaterInput::Runoff(40));
    assert_eq!(serde_json::to_string(&plan).unwrap(), legacy);
    let both = r#"{"spillway":{"id":1,"at":[48,-40],"release_lps":1450},"runoff_mm_day":40,"rainfall_mm_day":40}"#;
    assert!(serde_json::from_str::<Hydrology>(both).is_err());
    let flood = legacy.replace("\"runoff_mm_day\":40", "\"rainfall_mm_day\":101");
    assert!(serde_json::from_str::<Hydrology>(&flood).is_err());
    // The most water the course carries, on land of this age.
    let peak_flow = |age: f32, water| {
        let relief = crate::Relief {
            age,
            ..recipe().highland_relief()
        };
        let land = relief.bake().unwrap();
        let height = lattice_height(&land);
        let graph = relief.drainage(|p| height(p) as f32);
        let path = graph.course(Hydrology { water, ..plan }, &height).unwrap();
        path.iter().map(|s| s.q).fold(0., f64::max)
    };
    let rain = WaterInput::Rainfall(40);
    let young = peak_flow(0., rain);
    // The same rain gives older, soiled land a smaller river.
    assert!(peak_flow(12., rain) < young);
    // Soil only takes water away: rain never beats the same direct runoff.
    assert!(young < peak_flow(0., plan.water));
}

#[test]
fn painted_rain_and_soak_scale_the_river_and_survive_the_wire() {
    let mut session = crate::Session::default();
    let terrain = r#"{"op":"terrain","relief":{"seed":73,"side":384,"peak":14,"half_pass":10,"age":4},"hydrology":{"spillway":{"id":1,"at":[48,-40],"release_lps":1450},"rainfall_mm_day":30}}"#;
    session
        .apply(serde_json::from_str(terrain).unwrap())
        .unwrap();
    let original = session.world.hydrology.unwrap();
    let print = |s: &crate::Session| crate::fingerprint::Section::plan(&s.world).finish();
    let unpainted = print(&session);
    let land = session.world.relief.clone().unwrap();
    let height = lattice_height(&land);
    let graph = land.plan.drainage(|p| height(p) as f32);
    let flow = |plan| {
        let path = graph.course(plan, &height).unwrap();
        path.iter().map(|s| s.q).fold(0., f64::max)
    };
    let paint = |session: &mut crate::Session, input: &str, strength: i16, erase: bool| {
        let stroke = serde_json::json!({"op": "paint", "input": input, "at": [0, 0],
            "radius": 192, "strength": strength, "erase": erase});
        session
            .apply(serde_json::from_value(stroke).unwrap())
            .map(drop)
    };
    // More rain over the valley swells the river; more soak takes it back.
    paint(&mut session, "rain", 100, false).unwrap();
    let rained = session.world.hydrology.unwrap();
    assert!(flow(rained) > flow(original));
    paint(&mut session, "soak", 150, false).unwrap();
    let soaked = session.world.hydrology.unwrap();
    assert!(flow(soaked) < flow(rained));
    // The layers export, reopen equal and enter the plan's identity.
    let wire = serde_json::to_string(&soaked).unwrap();
    assert!(wire.contains(r#""paint":{"rain":[["#) && wire.contains(r#""soak":[["#));
    assert_eq!(serde_json::from_str::<Hydrology>(&wire).unwrap(), soaked);
    assert_ne!(print(&session), unpainted);
    // A refused stroke leaves the session as it was.
    let world = serde_json::to_string(&session.world).unwrap();
    assert!(paint(&mut session, "wind", 50, false).is_err());
    assert_eq!(serde_json::to_string(&session.world).unwrap(), world);
    // Direct runoff soaks nothing, so soak strokes are refused under it;
    // erasing stale soak paint stays allowed.
    let runoff = Hydrology {
        water: WaterInput::Runoff(30),
        ..soaked
    };
    let soak = |erase| Stroke {
        input: "soak".into(),
        at: [0., 0.],
        radius: 192.,
        strength: 50,
        erase,
    };
    assert!(soak(false).check(&runoff, 384).is_err());
    assert!(soak(false).check(&soaked, 384).is_ok() && soak(true).check(&runoff, 384).is_ok());
    // Erasing both layers is the unpainted plan again, hash included.
    paint(&mut session, "rain", 0, true).unwrap();
    paint(&mut session, "soak", 0, true).unwrap();
    assert_eq!(session.world.hydrology, Some(original));
    assert_eq!(print(&session), unpainted);
}

#[test]
fn no_cycles_and_each_confluence_and_outlet_conserves_runoff() {
    let relief = recipe().highland_relief();
    let dry = relief.bake().unwrap();
    let height = lattice_height(&dry);
    let graph = relief.drainage(|p| height(p) as f32);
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
fn winding_channels_leave_the_drainage_grid() {
    for seed in [72, 73, 82] {
        let input = Recipe { seed, ..recipe() };
        let land = input.highland_relief().bake().unwrap();
        let height = lattice_height(&land);
        let graph = land.plan.drainage(|p| height(p) as f32);
        let water = input.hydrology.unwrap();
        let river = graph.river(water, seed, height).unwrap();
        let [x, z] = water.spillway.at;
        assert_eq!(river.path[0].at, DVec2::new(x.into(), z.into()));

        // Weight by metres, not sample count. Include near-straights:
        // a tiny perturbation of a lattice run should not count as a bend.
        let mut total = 0.;
        let mut aligned = 0.;
        for pair in river.path.windows(2) {
            let d = pair[1].at - pair[0].at;
            let angle = d.to_angle().to_degrees();
            total += d.length();
            if (angle - 45. * (angle / 45.).round()).abs() <= 3. {
                aligned += d.length();
            }
        }
        let share = aligned / total;
        println!("seed {seed}: {share:.6} near grid");
        assert!(share < 0.21, "seed {seed}: {share:.3} near grid");
        // Seed 82's full reverse bend fits at reference flow but its
        // high-flow sections disconnect. The default scene edits to 2600.
        let mut edit = water;
        edit.spillway.release_lps = if seed == 73 { 2600 } else { 8000 };
        let edited = graph.river(edit, seed, height).unwrap();
        assert!(river.stations().eq(edited.stations()));
    }
}

#[test]
fn fitted_profile_conserves_release_and_water_stays_above_the_cut() {
    let recipe = recipe();
    let relief = recipe.highland_relief();
    let h = recipe.hydrology.unwrap();
    let dry = relief.bake().unwrap();
    let height = lattice_height(&dry);
    let graph = relief.drainage(|p| height(p) as f32);
    let river = graph.river(h, recipe.seed, height).unwrap();
    let mut changed = h;
    changed.spillway.release_lps += 1000;
    let high = graph.river(changed, recipe.seed, height).unwrap();
    assert!(river.path.len() > 100);
    for pair in river.path.windows(2) {
        assert!(pair[0].head >= pair[1].head);
        assert!(pair[0].q <= pair[1].q);
    }
    for (a, b) in river.path.iter().zip(&high.path) {
        assert_eq!(a.at, b.at);
        assert!((b.q - a.q - 1000.).abs() < 1e-8);
    }
    // The river only cuts the bed. The settlement can now raise dry
    // land for its approach, so measure before grading the parcels.
    let mut world = World::default();
    world.set_terrain(relief, Some(h)).unwrap();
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
            age: 0.,
            side,
            seed,
            half_pass,
            peak: 14.,
        };
        let land = relief.bake().unwrap();
        let height = lattice_height(&land);
        let graph = relief.drainage(|p| height(p) as f32);
        for (release_lps, runoff_mm_day) in [(50, 0), (50, 100), (8000, 0), (8000, 100), (1450, 20)]
        {
            let plan = Hydrology {
                spillway: Spillway {
                    id: 1,
                    at,
                    release_lps,
                },
                water: WaterInput::Runoff(runoff_mm_day),
                paint: Default::default(),
            };
            let river = graph
                .river(plan, seed, height)
                .unwrap_or_else(|e| panic!("{relief:?}, {plan:?}: {e}"));
            check_footprint(&river, &land);
            let cut =
                |x, z| height(IVec2::new(x, z).as_dvec2()) - f64::from(river.corridor[&(z, x)].0);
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
            age: 0.,
            side: 96,
            seed,
            half_pass: 10,
            peak: 14.,
        };
        let land = relief.bake().unwrap();
        let height = lattice_height(&land);
        let mut plan = recipe().hydrology.unwrap();
        plan.spillway.at = [24, -16];
        let graph = relief.drainage(|p| height(p) as f32);
        match graph.river(plan, seed, height) {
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
    segment: usize,
    arc: f64,
    distance: f64,
    head: f64,
    grade: f64,
    axis: DVec2,
    inside: bool,
    dry_divide: bool,
}

// Independent level-ground section test. Use the projected course,
// relief seed and published lake stages, never the fit's bank flags,
// cut/width helpers, transport weights or velocities.
fn inside_section(path: &[Station], seed: u32, s: Station, a: &Projected, lake: bool) -> bool {
    let d = a.distance;
    if d >= 10. || (a.stage - s.head).abs() > TOLERANCE {
        return false;
    }
    let end = path.last().unwrap().at;
    let capacity = (2.9 - 0.7 * smooth(a.arc / 13.)).min(2.85);
    if s.head != path.last().unwrap().head && d <= capacity {
        return true;
    }

    // Solve the 25 mm contour on a level bed. At the thread's
    // projection the downstream overrun and native rise are both zero.
    let from = s.at.distance(path[0].at);
    let spring = smooth(from / 16.);
    let hollow = 1. - smooth(from / 3.);
    let rapid = smooth(a.grade / 0.18);
    let flow = if lake && a.grade == 0. {
        1.45
    } else {
        (s.q / 1000.).max(1.1)
    }
    .sqrt();
    let broad = noise(seed ^ 0x1ba5, s.at, 6.);
    let grit = noise(seed ^ 0xcd49, s.at, 2.);
    let radius = (0.75
        + 0.9 * spring
        + 0.85 * flow
        + 0.56 * smooth(from / 26.)
        + 1.35 * hollow
        + 0.6 * broad * (1. - rapid)
        - 0.52 * rapid)
        .clamp(1.05, 4.5);
    let sigma = (radius * (1. + 0.38 * broad + 0.22 * grit)).max(1.3);
    let depth =
        spring * (0.38 + 0.19 * flow - 0.05 * rapid) + (1. - spring) * (0.26 + 0.03 * hollow);
    let edge = 10. - d;
    let channel = depth * smooth(edge / 10.) * (-(d / sigma).powi(2)).exp();
    let shelf = smooth((22. - s.at.distance(end)) / 12.)
        * smooth(from / 12.)
        * (0.87 + 0.22 * broad + 0.09 * grit)
        * smooth((9. + 1.8 * broad + 0.6 * grit - d) / 7.)
        * smooth(edge / 5.);
    let core = (0.35 * depth).max(0.18) * smooth((1.5 - d) / 0.75);
    0.1 * edge.powi(2) * (1. + 0.1 * edge) >= 0.025 && channel.max(shelf).max(core) >= 0.025
}

// Grow the least set reachable from the core by valid outward steps.
// Exclude both banks of an opposed divide before testing reachability.
fn flowing(reaches: &HashMap<IVec2, Projected>) -> HashSet<IVec2> {
    let mut found = HashSet::new();
    let mut fringe = Vec::new();
    for (&p, a) in reaches {
        if a.distance <= 0.9 {
            found.insert(p);
        } else if a.inside
            && !neighbours(p).any(|q| {
                reaches
                    .get(&q)
                    .is_some_and(|b| b.inside && a.axis.dot(b.axis) < 0.)
            })
        {
            fringe.push(p);
        }
    }
    loop {
        let before = found.len();
        fringe.retain(|&p| {
            let a = reaches[&p];
            let linked = neighbours(p).filter(|q| found.contains(q)).any(|q| {
                let b = reaches[&q];
                b.distance <= a.distance
                    && (b.arc - a.arc).abs() <= 1.5 * (p - q).as_dvec2().length()
                    && (reaches.contains_key(&IVec2::new(p.x, q.y))
                        || reaches.contains_key(&IVec2::new(q.x, p.y)))
            });
            if linked {
                found.insert(p);
            }
            !linked
        });
        if found.len() == before {
            return found;
        }
    }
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
    boundary: usize,
    receded: usize,
}

fn check_pockets(reaches: &HashMap<IVec2, Projected>, moving: &HashSet<IVec2>, stats: &mut Steps) {
    let mut still: HashSet<_> = reaches
        .keys()
        .copied()
        .filter(|p| !moving.contains(p))
        .collect();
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
                    if moving.contains(&n) {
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

fn check_sections(river: &River, reaches: &HashMap<IVec2, Projected>, stats: &mut Steps) {
    let path = &river.path;
    let current = |p: IVec2| river.corridor[&(p.y, p.x)].1.current;
    let moving = flowing(reaches);
    check_pockets(reaches, &moving, stats);
    // A neighbouring dry sample on an opposed section might have
    // receded *after* the hairpin split. Allow only an extra stop
    // within one step of that divide, never extra moving water.
    for (&p, a) in reaches {
        let v = current(p);
        if moving.contains(&p) && a.dry_divide {
            stats.boundary += 1;
            stats.receded += usize::from(v == Vec2::ZERO);
        } else {
            assert_eq!(
                v != Vec2::ZERO,
                moving.contains(&p),
                "flow at {p} from {:?}: {v}, distance {}",
                path[0].at,
                a.distance
            );
        }
        for q in neighbours(p) {
            let Some(b) = reaches.get(&q) else { continue };
            let u = current(q);
            assert!(
                v.as_dvec2().dot(u.as_dvec2()) >= -1e-6,
                "opposing current {p} -> {q}"
            );
            if v != Vec2::ZERO && u != Vec2::ZERO {
                let turn = v.as_dvec2().angle_to(u.as_dvec2()).abs();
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
    if stats.receded > 0 {
        // Also check the larger pockets including any additional stops.
        let actual = moving
            .into_iter()
            .filter(|&p| current(p) != Vec2::ZERO)
            .collect();
        check_pockets(reaches, &actual, &mut Steps::default());
    }
}

fn check_footprint(river: &River, land: &crate::terrain::Field) -> Steps {
    let height = lattice_height(land);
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
    let end = river.path.last().unwrap();
    let pools: HashSet<_> = lakes
        .iter()
        .filter(|(p, y)| height(p.as_dvec2()) < **y)
        .map(|(_, y)| y.to_bits())
        .collect();
    let project = |p: IVec2, stage: Option<f64>| {
        let (distance, s, i, t, grade) = river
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
                    s,
                    i,
                    t,
                    (w[0].head - w[1].head) / delta.length(),
                )
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap();
        let direction = tangent(i).lerp(tangent(i + 1), t).normalize();
        let mut a = Projected {
            stage: stage.unwrap_or(s.head),
            segment: i,
            arc: arc[i] + t * (arc[i + 1] - arc[i]),
            distance,
            head: s.head,
            grade,
            axis: direction,
            inside: false,
            dry_divide: false,
        };
        let beyond = (p.as_dvec2() - end.at).dot(tangent(river.path.len() - 1));
        a.inside = (a.arc < *arc.last().unwrap() || beyond < 2.)
            && inside_section(
                &river.path,
                land.plan.seed,
                s,
                &a,
                pools.contains(&s.head.to_bits()),
            );
        a
    };
    let source = river.path[0];
    let mut wet = HashSet::new();
    for (&(z, x), &(bed, sample)) in &river.corridor {
        let p = IVec2::new(x, z);
        let cut = height(p.as_dvec2()) - f64::from(bed);
        assert!(cut >= 0.);
        assert!(cut <= 4.5 + TOLERANCE);
        for q in neighbours(p) {
            let (other, damp) = river.corridor.get(&(q.y, q.x)).map_or((0., 0.), |(y, s)| {
                (height(q.as_dvec2()) - f64::from(*y), s.wetness)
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
        let mut a = project(p, Some(surface));
        let distance = a.distance;
        let head = a.head;
        let upstream = river.path[a.segment].head;
        if distance > 0.9 && a.inside {
            a.dry_divide = neighbours(p).any(|q| {
                let (_, w) = river.corridor[&(q.y, q.x)];
                if w.depth > 0. {
                    return false;
                }
                let b = project(q, None);
                b.inside && a.axis.dot(b.axis) < 0.
            });
        }
        reaches.insert(p, a);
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
    check_sections(river, &reaches, &mut stats);
    for (&p, a) in &reaches {
        let current = river.corridor[&(p.y, p.x)].1.current;
        let direction = a.axis;
        let surface = a.stage;
        if current != Vec2::ZERO {
            stats.speed = stats.speed.max(current.length());
            stats.direction_error = stats
                .direction_error
                .max(current.as_dvec2().angle_to(direction).abs().to_degrees());
            assert!(current.as_dvec2().dot(direction) > 0.);
            assert!(
                current.as_dvec2().angle_to(direction).abs() < 1e-6,
                "{p}: {current}, course {direction}"
            );
        } else if height(p.as_dvec2()) + TOLERANCE < surface {
            assert!(
                river
                    .path
                    .iter()
                    .any(|s| (s.head - surface).abs() <= TOLERANCE),
                "uncontrolled submerged native shore {p}"
            );
        }
    }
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
    stats
}

#[test]
fn bank_replaces_even_a_flowing_grid_cell() {
    let mut world = World::default();
    let mut plan = recipe().hydrology.unwrap();
    plan.spillway.at = [24, -16];
    let relief = crate::Relief {
        age: 0.,
        side: 96,
        seed: 12,
        peak: 14.,
        half_pass: 10,
    };
    world.set_terrain(relief, Some(plan)).unwrap();
    let p = DVec2::new(44., 0.);
    let channel = world.water(p);
    assert!(channel.depth > 0. && channel.wetness > 0.);
    assert!(channel.current.x > 0. && channel.discharge_lps > 0.);
    // Both must differ from the dry, 5 m bank installed below.
    assert!(channel.surface_elevation.is_some());
    assert_ne!(channel.bed_elevation, 5.);

    // Valid maps keep banks on dry ground. Install only the span index
    // over the wet field so copying even one grid field is observable.
    // The east bank runs from x = 34 + 16/2 = 42 to 46.
    let span = serde_json::from_value(serde_json::json!({
        "center":[34,0],"size":[16,12],"height":5,"clear_height":3.25,
        "opening_width":5,"east_bank":{"length":4,"height":5}
    }))
    .unwrap();
    world.spans = crate::terrain::Spans::new([("pass".into(), span)].into(), None).unwrap();
    let bank = world.water(p);
    assert_eq!(bank.bed_elevation, 5.);
    assert_eq!(bank.surface_elevation, None);
    assert_eq!(bank.depth, 0.);
    assert_eq!(bank.wetness, 0.);
    assert_eq!(bank.current, DVec2::ZERO);
    assert_eq!(bank.discharge_lps, 0.);
}

#[test]
fn shoreline_facets_never_climb_towards_a_dry_corner() {
    let relief = crate::Relief {
        age: 0.,
        side: 96,
        seed: 7,
        half_pass: 10,
        peak: 14.,
    };
    let mut world = World::default();
    let mut h = recipe().hydrology.unwrap();
    h.spillway.at = [24, -24];
    h.spillway.release_lps = 8000;
    h.water = WaterInput::Runoff(100);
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
        age: 0.,
        side: 96,
        seed: 51,
        half_pass: 10,
        peak: 14.,
    };
    let land = relief.bake().unwrap();
    let height = lattice_height(&land);
    let graph = relief.drainage(|p| height(p) as f32);
    let mut h = recipe().hydrology.unwrap();
    h.spillway.at = [24, -16];
    let river = graph.river(h, 51, height).unwrap();
    assert!(height(river.path[1].at) > height(river.path[0].at));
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
    recipe.walls = Default::default();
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
        let height = lattice_height(&base);
        let built = now.elapsed();
        let graph = relief.drainage(|p| height(p) as f32);
        let solved = now.elapsed();
        let river = graph
            .river(recipe.hydrology.unwrap(), recipe.seed, height)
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
