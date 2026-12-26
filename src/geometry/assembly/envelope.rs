//! Test the skin as emitted. A corner check alone misses a beam which
//! crosses a hip, and testing just the wall silhouettes misses loose ends.
use super::*;

pub(super) fn protrusions(shell: &[Piece], tile: Paint) -> (f64, f64) {
    let mut wall: f64 = 0.;
    let mut trim: f64 = 0.;
    for panel in shell.iter().filter(|p| p.paint == tile) {
        let Shape::Triangle(abc) = panel.shape else {
            panic!("expected a tiled slope")
        };
        let [a, b, c] = abc.map(|p| p.as_dvec3());
        let n = (b - a).cross(c - a);
        assert!(n.y.abs() > EPS);
        // Over each triangle height difference is affine, so the worst
        // point is a vertex of the clipped face, including intersections
        // with hip diagonals, not necessarily a corner of the original box.
        for p in shell.iter().filter(|p| {
            p.paint != tile
                && p.hi.y >= panel.lo.y
                && p.lo.x <= panel.hi.x
                && p.hi.x >= panel.lo.x
                && p.lo.z <= panel.hi.z
                && p.hi.z >= panel.lo.z
        }) {
            for (_, face) in p.faces() {
                for q in clipped(face, &[a, b, c], V::Y * n.y.signum()) {
                    let above = (q - a).dot(n) / n.y;
                    if p.part == Part::Wall {
                        wall = wall.max(above);
                    } else {
                        trim = trim.max(above);
                    }
                }
            }
        }
    }
    (wall, trim)
}

fn outside(site: &Site, q: glam::Vec3) -> bool {
    let r = (q.as_dvec3() - origin(site)).abs();
    r.x > site.size.x * 0.5 + 0.005 || r.z > site.size.y * 0.5 + 0.005
}

// Every edge touching an outboard vertex (including the diagonals,
// corners and ridge ends) belongs to exactly two triangles. Each strip
// has a tile quad, fascia/bargeboard and soffit. Check the actual lower
// vertices too: a fan closed back to a point isn't a soffit.
fn closed_rim(site: &Site, shell: &[Piece], tile: Paint) -> bool {
    let outer = |q| outside(site, q);
    let rim: Vec<_> = shell
        .iter()
        .filter_map(|p| match p.shape {
            Shape::Triangle(v) if p.part == Part::Roof && v.into_iter().any(outer) => {
                Some((v, p.paint))
            }
            _ => None,
        })
        .collect();
    let strips = if site.construction.unwrap().roof == Roof::Hip {
        4
    } else {
        6
    };
    if rim.len() != strips * 6
        || rim.iter().filter(|(_, paint)| *paint == tile).count() != strips * 2
    {
        return false;
    }
    for &(v, paint) in &rim {
        if paint == tile
            && !rim.iter().any(|(s, finish)| {
                *finish != tile
                    && v.iter().all(|q| {
                        s.iter().any(|r| {
                            r.x == q.x && r.z == q.z && (q.y - r.y - 0.08).abs() < EPS as f32
                        })
                    })
            })
        {
            return false;
        }
        for i in 0..3 {
            let (a, b) = (v[i], v[(i + 1) % 3]);
            if (outer(a) || outer(b))
                && rim
                    .iter()
                    .filter(|(u, _)| u.contains(&a) && u.contains(&b))
                    .count()
                    != 2
            {
                return false;
            }
        }
    }
    true
}

// A returned edge must start at the actual tile vertices and end *in*
// the beam. The two triangles of each return must share their diagonal,
// meet the neighbouring returns at both corners, and close the gables.
pub(super) fn closed_top(site: &Site, shell: &[Piece], tile: Paint) -> bool {
    if !closed_rim(site, shell, tile) {
        return false;
    }
    let wall = site.wall_height.unwrap() + shell[0].lo.y as f32;
    let mut tiles = Vec::new();
    let mut returns = Vec::new();
    let mut gables = Vec::new();
    let mut rakes = Vec::new();
    for p in shell.iter().filter(|p| p.part == Part::Roof) {
        match p.shape {
            Shape::Triangle(v) if p.paint == tile => tiles.push(v),
            Shape::Triangle(v) if p.paint == site.construction.unwrap().plaster.paint() => {
                gables.push((v, p))
            }
            Shape::Triangle(v) if !v.into_iter().any(|q| outside(site, q)) => {
                if v.iter().any(|q| q.y < wall) && v.iter().any(|q| q.y >= wall) {
                    returns.push(v);
                } else {
                    rakes.push((v, p));
                }
            }
            _ => {}
        }
    }
    let gable = site.construction.unwrap().roof == Roof::Gable;
    if returns.len() != 8
        || gables.len() != if gable { 2 } else { 0 }
        || rakes.len() != 2 * gables.len()
    {
        return false;
    }
    let edge = |v: &[glam::Vec3; 3], a, b| v.contains(&a) && v.contains(&b);
    let joined = |a, b| tiles.iter().any(|v| edge(v, a, b));
    for (v, panel) in &gables {
        let touching: Vec<_> = rakes.iter().filter(|(_, r)| r.gap(panel) <= EPS).collect();
        if touching.len() != 2 {
            return false;
        }
        // Both rakes share the vertical mitre, meet the post and
        // close the plaster all the way to the actual tile ridge.
        let [left, right, shoulder] = *v;
        let Some(&tip) = touching[0].0.iter().find(|q| q.y > shoulder.y) else {
            return false;
        };
        if !touching.iter().all(|(f, _)| edge(f, shoulder, tip))
            || !shell.iter().any(|post| {
                post.part == Part::Roof
                    && post.aligned
                    && touching.iter().all(|(_, r)| r.gap(post) <= EPS)
                    && (shoulder.as_dvec3() - post.lo)
                        .min(post.hi - shoulder.as_dvec3())
                        .min_element()
                        >= 0.01 - EPS
            })
            || ![left, right].iter().all(|&heel| joined(heel, tip))
        {
            return false;
        }
        for i in 0..3 {
            let (a, b) = (v[i], v[(i + 1) % 3]);
            if a.y == b.y {
                if !returns.iter().any(|f| edge(f, a, b)) {
                    return false;
                }
            } else if !touching.iter().any(|(f, _)| edge(f, a, b)) {
                return false;
            }
        }
    }
    for v in &returns {
        for i in 0..3 {
            let (a, b) = (v[i], v[(i + 1) % 3]);
            if a.y != b.y {
                if returns.iter().filter(|f| edge(f, a, b)).count() != 2 {
                    return false;
                }
            } else if a.y >= wall {
                if !joined(a, b) && !gables.iter().any(|(f, _)| edge(f, a, b)) {
                    return false;
                }
            } else {
                // Both endpoints in one convex solid imply the whole
                // edge lands inside, not just its midpoint.
                if !shell.iter().any(|p| {
                    p.part == Part::Wall
                        && p.aligned
                        && [a, b].iter().all(|q| {
                            (q.as_dvec3() - p.lo).min(p.hi - q.as_dvec3()).min_element()
                                >= 0.01 - EPS
                        })
                }) {
                    return false;
                }
            }
        }
    }
    true
}

#[test]
fn wall_and_trim_stay_under_the_tile_skin() {
    let mut failures = [0; 3];
    let mut count = 0;
    let mut worst: f64 = 0.;
    for lip in [0.15, 0.32] {
        let mut data: serde_json::Value =
            serde_json::from_str(include_str!("../../../assets/buildings.json")).unwrap();
        for form in ["gable", "hip"] {
            data[form]["overhang"] = lip.into();
        }
        let kit = BuildingKit::load(&data.to_string()).unwrap();
        for (center, size) in [
            ([0., 0.], [4., 4.]),
            ([8191.9994, -9900.1435], [4.01, 6.127]),
            ([-4095.9997, 1500.317], [20., 4.]),
            ([0., 0.], [20., 20.]),
        ] {
            for side in SIDES {
                for roof in [Roof::Hip, Roof::Gable] {
                    for (wall, rise) in [(2.6, 0.5), (2.6, 4.), (3.2, 4.), (6., 0.5), (6., 4.)] {
                        let mut site = sample(center, side, Bay::Window);
                        site.size = size.into();
                        site.wall_height = Some(wall);
                        site.roof_rise = Some(rise);
                        site.construction.as_mut().unwrap().roof = roof;
                        // The sealed shell includes all walls, returns and
                        // structural trim. Authored coping/courses and the
                        // chimney are attached above that skin, not leaks.
                        assert_eq!(site.landmark, None);
                        let (plaster, tile) = super::super::pigments("b", &site);
                        for steps in [0, 2, 13, 24] {
                            let elevation = shelf(0., steps).rise() as f32;
                            let mut model = Model::default();
                            model.house(&site, plaster, tile, &kit);
                            model.translate(glam::Vec3::Y * elevation);
                            let pieces = parts(&model);
                            let shell = &pieces[..model.shell_end];
                            let flue = &pieces[pieces.len() - 2..];
                            assert_eq!(flue[0].paint, super::super::STONE);
                            assert!(flue[1].lo.y > f64::from(wall + rise + elevation));
                            let (a, b) = protrusions(shell, tile);
                            failures[0] += usize::from(a > EPS);
                            failures[1] += usize::from(b > EPS);
                            failures[2] += usize::from(!closed_top(&site, shell, tile));
                            worst = worst.max(a);
                            count += 1;
                        }
                    }
                }
            }
        }
    }
    eprintln!("envelope failures wall/trim/closure {failures:?} of {count}, worst wall {worst}");
    assert_eq!(count, 320 * 4);
    assert_eq!(failures, [0; 3]);
}
