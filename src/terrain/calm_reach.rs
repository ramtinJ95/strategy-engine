//! Shared water-surface grade diagnostic for settlement siting and inspection.
use crate::World;
use glam::DVec2;
use serde::Serialize;
use std::f64::consts::SQRT_2;

// Provisional surface grade in m/m (docs/roadmap.md, Phase 3).
const CALM_REACH_LIMIT: f64 = 0.15;

#[derive(Debug, Serialize)]
pub struct CalmReach {
    pub wet_samples: usize,
    pub max_grade: f64,
    pub first_over_limit: Option<GradeContact>,
}

#[derive(Debug, Serialize)]
pub struct GradeContact {
    pub rule: &'static str,
    pub limit: f64,
    pub from: [i32; 2],
    pub to: [i32; 2],
    pub surface_elevations: [f64; 2],
    pub grade: f64,
}

impl World {
    pub(crate) fn calm_reach(&self, min: [i32; 2], max: [i32; 2]) -> Result<CalmReach, String> {
        let field = self
            .relief
            .as_ref()
            .ok_or("calm_reach requires resident relief")?;
        // Validated resident sides are 96, 192 or 384 m. Check endpoints
        // before any arithmetic, even for a request spanning all of i32.
        let half = field.plan.half();
        for (lo, hi) in min.into_iter().zip(max) {
            if lo > hi {
                return Err("calm_reach min must not exceed max".into());
            }
            if lo < -half || hi > half {
                return Err(format!("calm_reach outside resident relief (+/-{half} m)"));
            }
        }
        Ok(scan(min, max, |x, z| {
            self.water(DVec2::new(x.into(), z.into())).surface_elevation
        }))
    }
}

fn scan(
    [left, top]: [i32; 2],
    [right, bottom]: [i32; 2],
    surface: impl Fn(i32, i32) -> Option<f64>,
) -> CalmReach {
    let mut report = CalmReach {
        wet_samples: 0,
        max_grade: 0.,
        first_over_limit: None,
    };
    // Two rows with dry sentinels. Read each vertex exactly once and
    // never consult a neighbour outside the requested window.
    let mut row = vec![None; (right - left + 3) as usize];
    let mut south = row.clone();
    let fill = |row: &mut [Option<f64>], z| {
        for (slot, x) in row[1..].iter_mut().zip(left..=right) {
            *slot = surface(x, z);
        }
    };
    fill(&mut row, top);
    for z in top..=bottom {
        if z < bottom {
            fill(&mut south, z + 1);
        } else {
            south.fill(None);
        }
        for x in left..=right {
            let i = (x - left + 1) as usize;
            let Some(a) = row[i] else { continue };
            report.wet_samples += 1;
            // Each undirected wet pair once, in E, SW, S, SE order.
            for (to, other, spacing) in [
                ([x + 1, z], row[i + 1], 1.),
                ([x - 1, z + 1], south[i - 1], SQRT_2),
                ([x, z + 1], south[i], 1.),
                ([x + 1, z + 1], south[i + 1], SQRT_2),
            ] {
                let Some(b) = other else { continue };
                let grade = (a - b).abs() / spacing;
                report.max_grade = report.max_grade.max(grade);
                if grade > CALM_REACH_LIMIT && report.first_over_limit.is_none() {
                    report.first_over_limit = Some(GradeContact {
                        rule: "surface_grade",
                        limit: CALM_REACH_LIMIT,
                        from: [x, z],
                        to,
                        surface_elevations: [a, b],
                        grade,
                    });
                }
            }
        }
        std::mem::swap(&mut row, &mut south);
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_reads_each_vertex_in_the_window_once_and_nothing_else() {
        for stage in [None, Some(0.)] {
            let reads = std::cell::RefCell::new(std::collections::BTreeSet::new());
            let report = scan([7, -3], [9, -2], |x, z| {
                assert!(
                    (7..=9).contains(&x) && (-3..=-2).contains(&z),
                    "outside: {x}, {z}"
                );
                assert!(reads.borrow_mut().insert((x, z)), "duplicate: {x}, {z}");
                stage
            });
            assert_eq!(reads.into_inner().len(), 6);
            assert_eq!(report.wet_samples, if stage.is_some() { 6 } else { 0 });
        }
    }

    #[test]
    fn exact_limit_is_not_over() {
        // The generated grid stores f32 depths. Supply exact f64 stages
        // here so this single eastward pair lands on the boundary.
        let report = scan([0, 0], [1, 0], |x, _| Some([0., 0.15][x as usize]));
        assert_eq!(report.max_grade, 0.15);
        assert!(report.first_over_limit.is_none());
    }

    #[test]
    fn first_contact_is_not_the_steepest() {
        // E from the NW corner drops 1/4 m. S drops 1 m and SE
        // drops 2 m diagonally. The later NE->SE drop is 1.75 m.
        let stages = [[2., 1.75], [1., 0.]];
        let report = scan([0, 0], [1, 1], |x, z| Some(stages[z as usize][x as usize]));
        let first = report.first_over_limit.unwrap();
        assert_eq!((first.from, first.to, first.grade), ([0, 0], [1, 0], 0.25));
        assert_eq!(report.wet_samples, 4);
        assert_eq!(report.max_grade, 1.75);
    }

    #[test]
    fn dry_corners_leave_one_diagonal() {
        let report = scan([-1, -1], [0, 0], |x, z| (x == z).then_some(f64::from(x)));
        let first = report.first_over_limit.unwrap();
        assert_eq!((first.from, first.to), ([-1, -1], [0, 0]));
        assert_eq!(report.wet_samples, 2);
        assert_eq!(report.max_grade, 1. / 2_f64.sqrt());
    }
}
