//! Integrate the finished, clipped facets, not a design parabola.
use super::{River, Work, neighbours};
use glam::{DVec2, IVec2, Vec2};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

const LIMIT: f64 = 5.;
const TILE: i32 = 32;
const STRIDE: usize = TILE as usize + 1;
const SAMPLES: i32 = 16;
const SECTIONS: i32 = 8;

// A row of the discharge integral. For fixed bed and stage each
// vertex's contribution is linear in its two velocity components.

struct Gate {
    at: DVec2,
    axis: DVec2,
    flow: f64,
    weights: Vec<(usize, f64)>,
    norm: f64,
}

impl Gate {
    fn bulk(&self) -> f64 {
        self.flow / self.weights.iter().map(|(_, a)| *a).sum::<f64>()
    }

    fn error(&self, v: &[DVec2]) -> f64 {
        self.flow
            - self
                .weights
                .iter()
                .map(|&(i, w)| v[i].dot(self.axis) * w)
                .sum::<f64>()
    }
}

// A transect can leave the water and re-enter between two wet
// midpoints. A clipped facet is convex: any intervening patch of
// dry ground must cross a triangle edge. Each step is shorter than
// the spacing of the x, z and x-z grid lines.
fn dry_between(grid: &super::super::Lattice, a: DVec2, b: DVec2) -> bool {
    [(a.x, b.x), (a.y, b.y), (a.x - a.y, b.x - b.y)]
        .into_iter()
        .any(|(u, v)| {
            let line = u.min(v).ceil();
            line > u.min(v)
                && line < u.max(v)
                && grid.water_at(a.lerp(b, (line - u) / (v - u))).depth <= 0.
        })
}

impl River {
    pub(super) fn transport(&mut self, half: i32, work: &mut Work) -> Result<(), String> {
        let mut ids = HashMap::new();
        let mut axis = vec![];
        let mut speed = vec![];
        let mut gates = vec![];
        let mut tile = None;
        let tangent = |k: usize| {
            (self.path[(k + 1).min(self.path.len() - 1)].at - self.path[k.saturating_sub(1)].at)
                .normalize()
        };
        for (i, pair) in self.path.windows(2).enumerate() {
            work.flood()?;
            for slice in 0..SECTIONS {
                let t = f64::from(slice) / f64::from(SECTIONS);
                let s = pair[0].between(pair[1], t);
                if s.at.distance(self.path.last().unwrap().at) < 6. {
                    continue;
                }
                let normal = tangent(i).lerp(tangent(i + 1), t).normalize();
                // A fixed-size scratch window even on a strip bake.
                // The wet corridor includes every adjacent dry bed.
                let origin = ((s.at / 8.).floor() * 8. - 10.).clamp(
                    DVec2::splat(-f64::from(half)),
                    DVec2::splat(f64::from(half - TILE)),
                );
                if tile.as_ref().is_none_or(|(o, _, _)| *o != origin) {
                    let mut bed = vec![0.; STRIDE * STRIDE];
                    let water = self.carve(origin, STRIDE, &mut bed);
                    tile = Some((
                        origin,
                        super::super::Lattice::with_water(
                            origin,
                            TILE as usize,
                            0,
                            bed,
                            Some(water),
                        ),
                        vec![None; STRIDE * STRIDE],
                    ));
                }
                let (_, grid, local) = tile.as_mut().unwrap();
                let water = grid.water.as_ref().unwrap();
                let mut row = BTreeMap::new();
                // Each sample contributes depth times its barycentric
                // current weights. Never continue across a dry spit.
                for side in [-1., 1.] {
                    let mut previous = s.at;
                    for j in 0..9 * SAMPLES {
                        let p = s.at
                            + normal.perp() * (side * (f64::from(j) + 0.5) / f64::from(SAMPLES));
                        let depth = grid.water_at(p).depth;
                        if depth <= 0. || dry_between(grid, previous, p) {
                            break;
                        }
                        previous = p;
                        let (indices, bary) = grid.facet(p);
                        for (k, b) in indices.into_iter().zip(bary) {
                            let tangent = water[k].current;
                            if tangent == Vec2::ZERO || b == 0. {
                                continue;
                            }
                            let id = *local[k].get_or_insert_with(|| {
                                let key = (
                                    origin.y as i32 + (k / STRIDE) as i32,
                                    origin.x as i32 + (k % STRIDE) as i32,
                                );
                                *ids.entry(key).or_insert_with(|| {
                                    axis.push(tangent.as_dvec2().normalize());
                                    speed.push(f64::INFINITY);
                                    axis.len() - 1
                                })
                            });
                            *row.entry(id).or_insert(0.) += b * depth / f64::from(SAMPLES);
                        }
                    }
                }
                let flow = s.q * 0.001;
                let area = row.values().sum::<f64>();
                if area * LIMIT < flow * 0.91 {
                    return Err(format!(
                        "spillway cannot sustain a descending channel: section at {:?} cannot carry release at 5 m/s",
                        s.at
                    ));
                }
                for &j in row.keys() {
                    speed[j] = speed[j].min(flow / area);
                }
                gates.push(Gate {
                    at: s.at,
                    axis: normal,
                    flow,
                    norm: row.values().map(|w| w * w).sum(),
                    weights: row.into_iter().collect(),
                });
            }
        }
        if gates.is_empty() {
            return Err("spillway cannot sustain a descending channel: no free section".into());
        }
        let v = solve(&gates, &axis, &speed, work)?;
        let mut rim = vec![];
        self.extend_caps(&ids, &axis, &v, &gates, &mut rim);
        for (&key, &j) in &ids {
            self.corridor.get_mut(&key).unwrap().1.current = v[j].as_vec2();
        }
        for (key, current) in rim {
            self.corridor.get_mut(&key).unwrap().1.current = current;
        }
        self.check_still(work)
    }
}

fn solve(
    gates: &[Gate],
    axis: &[DVec2],
    speed: &[f64],
    work: &mut Work,
) -> Result<Vec<DVec2>, String> {
    let mut v: Vec<_> = axis
        .iter()
        .zip(speed)
        .map(|(&a, &u)| a * u.min(LIMIT))
        .collect();
    // Adjacent transects share vertices. Project their linear
    // constraints jointly, with a speed disk on each unknown.
    // A capped iterate is never evidence of a feasible solution.
    let mut incident = vec![vec![]; axis.len()];
    for (k, g) in gates.iter().enumerate() {
        for &(i, _) in &g.weights {
            incident[i].push(k);
        }
    }
    let mut queue = VecDeque::from_iter(0..gates.len());
    let mut queued = vec![true; gates.len()];
    let mut visits = vec![0; gates.len()];
    while let Some(k) = queue.pop_front() {
        work.flood()?;
        queued[k] = false;
        let g = &gates[k];
        let mut error = g.error(&v);
        // Try to hit the centre first. Where rows compete on
        // a tight bend, solve the tolerance bands instead. Stop
        // requeueing settled neighbours; verify every row below.
        let band = if visits[k] < 4 {
            0.015
        } else if visits[k] < 24 {
            0.045
        } else {
            0.075
        };
        if error.abs() <= g.flow * (band + 0.005) {
            continue;
        }
        error -= error.signum() * g.flow * band;
        visits[k] += 1;
        for &(i, w) in &g.weights {
            let u = v[i] + g.axis * (1.45 * error * w / g.norm);
            let forward = axis[i].dot(u);
            v[i] = (u + axis[i] * (0.01 * speed[i] - forward).max(0.)).clamp_length_max(LIMIT);
            for &j in &incident[i] {
                if j != k && !queued[j] && visits[j] < 384 {
                    queued[j] = true;
                    queue.push_back(j);
                }
            }
        }
    }
    for g in gates {
        if g.error(&v).abs() > g.flow * 0.09 {
            return Err(format!(
                "spillway cannot sustain a descending channel: release incompatible with 5 m/s at {:?}",
                g.at
            ));
        }
    }
    Ok(v)
}

impl River {
    fn extend_caps(
        &self,
        ids: &HashMap<(i32, i32), usize>,
        axis: &[DVec2],
        v: &[DVec2],
        gates: &[Gate],
        rim: &mut Vec<((i32, i32), Vec2)>,
    ) {
        // On the launch and receiving caps the normal cuts end. Carry
        // their measured bulk velocity to the lips; the terminal pool
        // absorbs the current over its last six metres. One partially
        // wet facet can lie between the shoreline and a sampled ray.
        let source = self.path[0].at;
        let end = self.path.last().unwrap().at;
        for (&key, &(_, w)) in &self.corridor {
            if w.current == Vec2::ZERO || ids.contains_key(&key) {
                continue;
            }
            let p = IVec2::new(key.1, key.0);
            let at = p.as_dvec2();
            let tangent = w.current.as_dvec2();
            let distance = (end - at).dot((end - self.path[self.path.len() - 2].at).normalize());
            let mut u = 0.;
            let mut n = 0;
            if w.depth > 0. {
                for q in neighbours(p) {
                    if let Some(&j) = ids.get(&(q.y, q.x))
                        && self.corridor[&(q.y, q.x)].1.depth > 0.
                        && axis[j].dot(tangent) > 0.8
                    {
                        u += v[j].dot(axis[j]);
                        n += 1;
                    }
                }
            }
            let speed = if w.depth <= 0. {
                0.
            } else if at.distance(end) < 10.
                && let Some(g) = gates.last()
            {
                g.bulk() * super::smooth((distance + 2.) / 8.)
            } else if at.distance(source) < 3.
                && let Some(g) = gates.first()
            {
                g.bulk()
            } else if n > 0 {
                u / f64::from(n)
            } else {
                0.
            };
            rim.push((key, w.current * speed as f32));
        }
    }

    fn check_still(&self, work: &mut Work) -> Result<(), String> {
        work.walk(self.corridor.len())?;
        let mut still = HashSet::new();
        for (&(z, x), &(bed, w)) in &self.corridor {
            if w.depth <= 0. {
                continue;
            }
            if w.current.length() > 5.00001 {
                return Err(format!(
                    "spillway cannot sustain a descending channel: cap too fast near [{x},{z}]"
                ));
            }
            if w.current != Vec2::ZERO {
                continue;
            }
            let p = IVec2::new(x, z);
            still.insert(p);
            for q in neighbours(p) {
                let (y, s) = self.corridor[&(q.y, q.x)];
                if s.depth > 0. && (bed + w.depth - y - s.depth).abs() > 0.03 {
                    return Err(format!(
                        "spillway cannot sustain a descending channel: quiescent water step near [{x},{z}] to {q:?}"
                    ));
                }
            }
        }
        let mut stack = vec![];
        for &(z, x) in self.corridor.keys() {
            let p = IVec2::new(x, z);
            if !still.remove(&p) {
                continue;
            }
            let mut hi = f32::NEG_INFINITY;
            let mut lo = f32::INFINITY;
            stack.push(p);
            while let Some(p) = stack.pop() {
                work.flood()?;
                let (y, s) = self.corridor[&(p.y, p.x)];
                lo = lo.min(y + s.depth);
                hi = hi.max(y + s.depth);
                if hi - lo > 0.03 {
                    return Err(format!(
                        "spillway cannot sustain a descending channel: tilted still water near {p:?}"
                    ));
                }
                for q in neighbours(p).take(4) {
                    if still.remove(&q) {
                        stack.push(q);
                    }
                }
            }
        }
        Ok(())
    }
}
