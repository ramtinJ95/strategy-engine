//! Siting only, not permission to excavate or a check for roads and sites.
use super::{Field, too_steep};
use glam::DVec2;
use std::ops::RangeInclusive;

#[derive(Debug, PartialEq)]
pub(crate) struct Crest {
    pub x: i32,
    pub cover: RangeInclusive<i32>,
}

impl Field {
    // Look east from the pass at z=0. Allow four metres of cover either
    // side of the crossing and reserve two more metres at each outer end.
    // At most 39 columns of five samples and 27 * 40 facet checks.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "no cave generation until siting is approved")
    )]
    pub(crate) fn dry_crest(&self) -> Result<Crest, &'static str> {
        const INSET: i32 = 6;
        const MAX_CANDIDATES: i32 = 27;
        if self.grid.water.is_some() {
            return Err("crest search requires dry relief");
        }
        let pass = i32::from(self.plan.half_pass);
        let edge = self.plan.half();
        let first = pass + INSET;
        let last = edge - INSET;
        if last - first + 1 > MAX_CANDIDATES {
            return Err("crest search exceeds 27 candidates");
        }

        let height = |x: i32, z: i32| f64::from(self.grid.sample(DVec2::new(x.into(), z.into())).0);
        let mut start = pass;
        // The extra stop closes a final run without reading past the map.
        for stop in pass..=edge + 1 {
            if stop <= edge && (-2..=2).all(|z| height(stop, z) >= 4.) {
                continue;
            }
            // Only search within one uninterrupted run. Lowest eligible x wins.
            let end = stop - 1;
            for x in first.max(start + 4)..=last.min(end - 4) {
                // Screen BOTH triangles in every cell of the bounding window
                // of a 0.6 m body walking z=-4..4, including both end caps.
                let clear = (x - 1..=x).all(|i| {
                    (-5..5).all(|j| {
                        let nw = height(i, j);
                        let se = height(i + 1, j + 1);
                        [height(i + 1, j), height(i, j + 1)]
                            .into_iter()
                            .all(|corner| !too_steep(nw, corner, se, 0.3))
                    })
                });
                if clear {
                    return Ok(Crest {
                        x,
                        cover: start..=end,
                    });
                }
            }
            start = stop + 1;
        }
        Err("no qualifying dry crest")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Landscape, Recipe, Relief, regions, terrain::Lattice};
    use rusqlite::{Connection, OpenFlags};

    #[test]
    fn dry_crest_matches_the_baked_rows_across_the_seam() {
        let recipe = Recipe {
            seed: 73,
            landscape: Landscape::Highlands,
            homes: 0,
            trees: 0,
            rocks: 0,
            ..Recipe::default()
        };
        let path = std::env::temp_dir().join(format!("crest-{}.sqlite", std::process::id()));
        regions::bake(recipe, &path).unwrap();
        let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let rows: [Vec<u8>; 2] = [0, 1].map(|z| {
            db.query_row("SELECT samples FROM terrain WHERE x=1 AND z=?", [z], |r| {
                r.get(0)
            })
            .unwrap()
        });
        drop(db);
        std::fs::remove_file(path).unwrap();

        // Independent of the lattice sampler: each east page stores 49
        // vertices plus one halo each side. The south page owns z=0.
        let h = |x: i32, z: i32| {
            let page = usize::from(z >= 0);
            let row = if z >= 0 { z + 1 } else { z + 49 };
            let i = 4 * (51 * row + x + 1) as usize;
            f64::from(f32::from_le_bytes(rows[page][i..i + 4].try_into().unwrap()))
        };
        assert_eq!(h(22, 0), 12.386970520019531);
        let covered: Vec<_> = (10..=48)
            .filter(|&x| (-2..=2).all(|z| h(x, z) >= 4.))
            .collect();
        assert_eq!(covered, (16..=30).chain(40..=41).collect::<Vec<_>>());

        // Only x=20..26 have four covered columns on both sides. Take the
        // worst L1 gradient over each pair of triangles, including cap cells.
        let mut clear = Vec::new();
        for x in 20..=26 {
            let mut worst = 0_f64;
            for i in [x - 1, x] {
                for j in -5..5 {
                    let (a, b, c, d) = (h(i, j), h(i + 1, j), h(i + 1, j + 1), h(i, j + 1));
                    worst = worst
                        .max((b - a).abs() + (c - b).abs())
                        .max((d - a).abs() + (c - d).abs());
                }
            }
            // Restate the floor step plus 0.04 m so the oracle doesn't import BODY_CLEARANCE.
            if worst * 0.3 < f64::from(0.18_f32) + 0.04 {
                clear.push(x);
            }
        }
        assert_eq!(clear, [22]);
        let plan = recipe.highland_relief();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        for workers in [None, Some(&pool)] {
            let field = plan.build(workers);
            assert_eq!(
                field.dry_crest(),
                Ok(Crest {
                    x: 22,
                    cover: 16..=30
                })
            );
        }
    }

    fn patch(side: u16, half_pass: u8, h: impl Fn(i32, i32) -> f32) -> Field {
        let plan = Relief {
            age: 0.,
            seed: 0,
            peak: 5.,
            side,
            half_pass,
        };
        let half = plan.half();
        let mut heights = Vec::new();
        for z in -half..=half {
            for x in -half..=half {
                heights.push(h(x, z));
            }
        }
        let grid = Lattice::new(DVec2::splat(-f64::from(half)), side.into(), 0, heights);
        Field {
            plan,
            grid: grid.into(),
            fills: Vec::new(),
            bench: None,
            base: None,
            moved: Default::default(),
            decks: Default::default(),
        }
    }

    #[test]
    fn first_island_must_have_cover_and_clear_the_feet() {
        // The column at x=15 is just too thin. The centre line stays
        // unchanged as a side corner of the first island drops below 4 m.
        let islands = |corner, bump| {
            patch(56, 4, |x, z| match x {
                6 if z == -2 => corner,
                9 if z == 5 => bump,
                6..=14 | 16..=24 => 4.,
                15 => 4_f32.next_down(),
                _ => 0.,
            })
        };
        assert_eq!(
            islands(4., 4.).dry_crest(),
            Ok(Crest {
                x: 10,
                cover: 6..=14
            })
        );
        // Either lose cover or keep all nine columns but fail steepness
        // at the only eligible centre (x=10). Return the second run itself.
        for field in [islands(4_f32.next_down(), 4.), islands(4., 4.5)] {
            assert_eq!(
                field.dry_crest(),
                Ok(Crest {
                    x: 20,
                    cover: 16..=24
                })
            );
        }
    }

    #[test]
    fn dry_crest_checks_the_full_30_cm_radius() {
        // Only x=10 fits. The spike at (9,5) contributes |h-4| twice.
        // 2(h-4) * 0.3 = f64::from(0.18_f32) + 0.04 at h ≈ 4.366666679.
        // The adjacent stored heights straddling it give rises of
        // 0.219999790 m and 0.220000076 m respectively.
        let below = 4.366_666_3_f32;
        let crest = |h| patch(32, 4, |x, z| if (x, z) == (9, 5) { h } else { 4. }).dry_crest();
        assert_eq!(
            crest(below),
            Ok(Crest {
                x: 10,
                cover: 4..=16
            })
        );
        assert_eq!(crest(below.next_up()), Err("no qualifying dry crest"));
    }

    #[test]
    fn take_the_lowest_x_but_report_the_entire_run() {
        let flat = patch(48, 4, |_, _| 4.);
        assert_eq!(
            flat.dry_crest(),
            Ok(Crest {
                x: 10,
                cover: 4..=24
            })
        );
        assert_eq!(
            patch(48, 4, |_, _| 0.).dry_crest(),
            Err("no qualifying dry crest")
        );
    }

    #[test]
    fn both_end_caps_and_both_facets_must_clear_the_feet() {
        // Only x=10 fits. A half-metre corner spike outside the covered
        // strip makes one triangle's two half-metre gradients add to one.
        for spike in [(9, 5), (11, -5)] {
            let grid = patch(32, 4, |x, z| if (x, z) == spike { 4.5 } else { 4. });
            assert_eq!(grid.dry_crest(), Err("no qualifying dry crest"));
        }
        // The exact limit need not itself be representable by f32 samples.
        let limit = crate::geometry::BODY_CLEARANCE / 0.3;
        assert_eq!(0.3 * limit, crate::geometry::BODY_CLEARANCE);
        assert!(too_steep(0., limit, limit, 0.3));
        assert!(!too_steep(0., limit.next_down(), limit.next_down(), 0.3));
    }

    #[test]
    fn reject_an_oversized_search_before_testing_even_a_good_first_column() {
        // x=16..42: the 27th candidate is the only one with cover.
        let last = patch(96, 10, |x, _| if (38..=46).contains(&x) { 4. } else { 0. });
        assert_eq!(
            last.dry_crest(),
            Ok(Crest {
                x: 42,
                cover: 38..=46
            })
        );
        assert_eq!(
            patch(96, 9, |_, _| 4.).dry_crest(),
            Err("crest search exceeds 27 candidates")
        );
        let mut wet = patch(32, 4, |_, _| 4.);
        std::sync::Arc::get_mut(&mut wet.grid).unwrap().water =
            Some(vec![Default::default(); 33 * 33]);
        assert_eq!(wet.dry_crest(), Err("crest search requires dry relief"));
    }
}
