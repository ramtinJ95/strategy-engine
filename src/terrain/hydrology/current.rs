//! Integrate the finished, clipped facets, not a design parabola.
use super::{FitError, River, Work};
use glam::DVec2;
use std::collections::{BTreeMap, HashMap, VecDeque};

const LIMIT: f64 = 5.;
const TILE: i32 = 32;
const STRIDE: usize = TILE as usize + 1;
const SAMPLES: i32 = 16;
const SECTIONS: i32 = 8;

// Geometry alone decides the moving section and its direction. Only
// a positive scalar on this basis remains unknown at each vertex.
#[derive(Debug)]
pub(super) struct Flow {
    pub key: (i32, i32),
    pub axis: DVec2,
    pub station: f64,
}

#[derive(Debug)]
struct Gate {
    at: DVec2,
    station: f64,
    flow: f64,
    bulk: f64,
    weights: Vec<(usize, f64)>,
}

#[derive(Debug)]
pub(super) struct Transport {
    channel: Vec<Flow>,
    gates: Vec<Gate>,
    links: Vec<Vec<(usize, f64)>>,
    v: Vec<f64>,
}

impl Gate {
    fn flux(&self, v: &[f64]) -> f64 {
        self.weights.iter().map(|&(i, w)| v[i] * w).sum()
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
    pub(super) fn tangent(&self, i: usize, t: f64) -> DVec2 {
        let axis = |k: usize| {
            (self.path[(k + 1).min(self.path.len() - 1)].at - self.path[k.saturating_sub(1)].at)
                .normalize()
        };
        axis(i).lerp(axis(i + 1), t).normalize()
    }

    pub(super) fn transport(
        &mut self,
        half: i32,
        channel: Vec<Flow>,
        work: &mut Work,
    ) -> Result<Transport, FitError> {
        let ids: HashMap<_, _> = channel
            .iter()
            .enumerate()
            .map(|(i, f)| (f.key, i))
            .collect();
        let mut gates = vec![];
        let mut tile = None;
        for (i, pair) in self.path.windows(2).enumerate() {
            work.flood()?;
            for slice in 0..SECTIONS {
                let t = f64::from(slice) / f64::from(SECTIONS);
                let s = pair[0].between(pair[1], t);
                if s.at.distance(self.path.last().unwrap().at) < 6. {
                    continue;
                }
                let normal = self.tangent(i, t);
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
                let mut row = BTreeMap::new();
                // Each sample contributes depth times its barycentric
                // current weights. Never continue across a dry spit.
                for side in [-1., 1.] {
                    let mut previous = s.at;
                    for j in 0..9 * SAMPLES {
                        let p = s.at
                            + normal.perp() * (side * (f64::from(j) + 0.5) / f64::from(SAMPLES));
                        work.sample()?;
                        let depth = grid.water_at(p).depth;
                        if depth <= 0. || dry_between(grid, previous, p) {
                            break;
                        }
                        previous = p;
                        let (indices, bary) = grid.facet(p);
                        for (k, b) in indices.into_iter().zip(bary) {
                            if b == 0. {
                                continue;
                            }
                            let Some(id) = *local[k].get_or_insert_with(|| {
                                let key = (
                                    origin.y as i32 + (k / STRIDE) as i32,
                                    origin.x as i32 + (k % STRIDE) as i32,
                                );
                                ids.get(&key).copied()
                            }) else {
                                continue;
                            };
                            *row.entry(id).or_insert(0.) += b * depth / f64::from(SAMPLES);
                        }
                    }
                }
                let flow = s.q * 0.001;
                for (&id, w) in &mut row {
                    *w *= channel[id].axis.dot(normal);
                }
                let area = row.values().sum::<f64>();
                let throat = |reason| FitError {
                    reason,
                    throat: Some(s.at),
                };
                if row.values().filter(|w| **w > 0.).sum::<f64>() * LIMIT < flow * 0.91 {
                    return Err(throat(format!(
                        "spillway cannot sustain a descending channel: section at [{:.2},{:.2}] cannot carry release at 5 m/s",
                        s.at.x, s.at.y
                    )));
                }
                if flow / area >= LIMIT {
                    return Err(throat(format!(
                        "spillway cannot sustain a descending channel: wider section required near [{:.2},{:.2}]",
                        s.at.x, s.at.y
                    )));
                }
                if area <= 0. {
                    return Err(format!(
                        "spillway cannot sustain a descending channel: opposed section near [{:.2},{:.2}]",
                        s.at.x, s.at.y
                    ).into());
                }
                gates.push(Gate {
                    at: s.at,
                    station: i as f64 + t,
                    flow,
                    bulk: flow / area,
                    weights: row.into_iter().collect(),
                });
            }
        }
        let Some(last) = gates.last() else {
            return Err(String::from(
                "spillway cannot sustain a descending channel: no free section",
            )
            .into());
        };
        // At the spring lip, between transects and on the receiving
        // shelf extend the measured bulk of the nearest free section.
        let end = self.path.last().unwrap().at;
        let axis = self.tangent(self.path.len() - 2, 1.);
        let mut v = channel
            .iter()
            .map(|f| {
                let k = gates.partition_point(|g| g.station < f.station);
                if f.station > last.station {
                    let at = DVec2::new(f64::from(f.key.1), f64::from(f.key.0));
                    last.bulk * super::smooth(((end - at).dot(axis) + 2.) / 8.)
                } else {
                    let a = &gates[k.saturating_sub(1)];
                    let b = &gates[k];
                    if f.station - a.station < b.station - f.station {
                        a.bulk
                    } else {
                        b.bulk
                    }
                }
            })
            .collect::<Vec<_>>();
        // Constrain the variation not explained by measured section area.
        // These are homogeneous inequalities: reducing discharge cannot
        // turn the ratio test into a minimum speed.
        let mut links = vec![vec![]; channel.len()];
        for (i, f) in channel.iter().enumerate() {
            let p = glam::IVec2::new(f.key.1, f.key.0);
            for q in super::neighbours(p) {
                if let Some(&j) = ids.get(&(q.y, q.x)) {
                    let ratio = v[i] / v[j];
                    links[i].push((j, ratio.max(1. / ratio) * 8.));
                }
            }
        }
        solve(&gates, &mut v, &links, work)?;
        let solution = Transport {
            channel,
            gates,
            links,
            v,
        };
        solution.publish(self)?;
        Ok(solution)
    }
}

impl Transport {
    // At low flow the narrower cut can be poorly resolved. The original
    // cut is still available. Keep all measured areas and reprice every
    // gate: runoff means this is not a single global scale factor.
    pub(super) fn reduce(
        mut self,
        river: &mut River,
        change: f64,
        work: &mut Work,
    ) -> Result<(), String> {
        work.walk(self.gates.len() + self.channel.len() + river.corridor.len())?;
        for g in &mut self.gates {
            g.flow += change * 0.001;
        }
        for (f, v) in self.channel.iter().zip(&mut self.v) {
            let old = f64::from(river.corridor[&f.key].1.discharge_lps);
            *v *= (old + change) / old;
        }
        if self
            .gates
            .iter()
            .any(|g| (g.flux(&self.v) / g.flow - 1.).abs() > 0.09)
        {
            solve(&self.gates, &mut self.v, &self.links, work)?;
        }
        // Keep the corridor taper but propagate the lower wetness
        // outwards from actual water, not the former dry-bank values.
        let mut queue = VecDeque::new();
        for (&key, (_, w)) in &mut river.corridor {
            w.discharge_lps = (f64::from(w.discharge_lps) + change) as f32;
            if w.depth > 0. {
                w.wetness = w
                    .wetness
                    .min(0.65 + 0.18 * (w.discharge_lps * 0.001).sqrt());
                queue.push_back(key);
            } else {
                w.wetness = 0.;
            }
        }
        while let Some((z, x)) = queue.pop_front() {
            work.flood()?;
            let at = glam::IVec2::new(x, z);
            let damp = river.corridor[&(z, x)].1.wetness;
            for p in super::neighbours(at) {
                if let Some((_, w)) = river.corridor.get_mut(&(p.y, p.x)) {
                    let next = damp - 0.25 * (p - at).as_vec2().length();
                    if w.wetness < next {
                        w.wetness = next;
                        queue.push_back((p.y, p.x));
                    }
                }
            }
        }
        self.publish(river)
    }

    fn publish(&self, river: &mut River) -> Result<(), String> {
        for (i, (f, &speed)) in self.channel.iter().zip(&self.v).enumerate() {
            if self.links[i]
                .iter()
                .any(|&(j, r)| speed >= self.v[j] * r * 1.25)
            {
                return Err(format!(
                    "spillway cannot sustain a descending channel: abrupt section velocity near [{},{}]",
                    f.key.1, f.key.0
                ));
            }
            let u = (f.axis * speed).as_vec2();
            if !(speed > 0. && u.length() < LIMIT as f32) {
                return Err(format!(
                    "spillway cannot sustain a descending channel: release needs a wider section near [{},{}]",
                    f.key.1, f.key.0
                ));
            }
            river.corridor.get_mut(&f.key).unwrap().1.current = u;
        }
        Ok(())
    }
}

fn solve(
    gates: &[Gate],
    v: &mut [f64],
    links: &[Vec<(usize, f64)>],
    work: &mut Work,
) -> Result<(), String> {
    let mut incident = vec![vec![]; v.len()];
    for (k, g) in gates.iter().enumerate() {
        for &(i, _) in &g.weights {
            incident[i].push(k);
        }
    }
    let mut visits = vec![0; gates.len()];
    // Save the last 32 updates for conflicts. In that pass only
    // revisit rows still out of tolerance and their neighbours.
    for limit in [352, 384] {
        let finish = limit == 384;
        let mut queue = VecDeque::new();
        let mut queued = vec![false; gates.len()];
        for (i, g) in gates.iter().enumerate() {
            if !finish || (g.flux(v) / g.flow - 1.).abs() > 0.09 {
                queued[i] = true;
                queue.push_back(i);
            }
        }
        while let Some(k) = queue.pop_front() {
            work.flood()?;
            queued[k] = false;
            let g = &gates[k];
            let flux = g.flux(v);
            let error = g.flow - flux;
            // Fit close to the target first. When neighbouring rows
            // compete for the same few corners, leave both room inside
            // the 9% acceptance band instead of oscillating between them.
            let band = match visits[k] {
                _ if finish => 0.083,
                0..4 => 0.015,
                4..24 => 0.045,
                _ => 0.075,
            };
            if error.abs() <= g.flow * (band + 0.005) {
                continue;
            }
            let target = g.flow * (1. - error.signum() * band);
            if !flux.is_finite() || flux <= 0. {
                break;
            }
            // One Newton step along this row in log(v / (LIMIT - v)).
            // Its inverse has derivative v * (1 - v / LIMIT). There is no
            // transverse unknown and no projection onto a speed cap.
            let norm = g
                .weights
                .iter()
                .map(|&(i, w)| v[i] * (1. - v[i] / LIMIT) * w * w)
                .sum::<f64>();
            let correction = (target - flux) / norm;
            visits[k] += 1;
            for &(i, w) in &g.weights {
                v[i] = LIMIT / (1. + (LIMIT / v[i] - 1.) * (-correction * w).exp());
                if !(v[i] > 0. && v[i] < LIMIT) {
                    return Err(format!(
                        "spillway cannot sustain a descending channel: release flux did not converge at [{:.2},{:.2}]",
                        g.at.x, g.at.y
                    ));
                }
            }
            // Project each violating pair onto a = upper * b. Revisit
            // affected rows, including those outside this transect.
            for &(i, _) in &g.weights {
                for &(j, upper) in &links[i] {
                    let (a, b) = if v[i] >= v[j] { (i, j) } else { (j, i) };
                    let gap = v[a] - upper * v[b];
                    if gap > 0. {
                        let step = gap / (1. + upper * upper);
                        v[a] -= step;
                        v[b] += upper * step;
                        for &h in &incident[j] {
                            if !queued[h] && visits[h] < limit {
                                queued[h] = true;
                                queue.push_back(h);
                            }
                        }
                    }
                }
                for &j in &incident[i] {
                    if j != k && !queued[j] && visits[j] < limit {
                        queued[j] = true;
                        queue.push_back(j);
                    }
                }
            }
        }
    }
    for g in gates {
        let error = (g.flux(v) / g.flow - 1.).abs();
        if !error.is_finite() || error > 0.09 {
            return Err(format!(
                "spillway cannot sustain a descending channel: release flux did not converge at [{:.2},{:.2}]",
                g.at.x, g.at.y
            ));
        }
    }
    Ok(())
}
