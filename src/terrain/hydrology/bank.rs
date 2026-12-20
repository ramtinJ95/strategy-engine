//! Reconcile the proposed bed with the fitted water stages on the 1 m lattice.
use super::{MARGIN, River, Sample, TOLERANCE, smooth};
use glam::{DVec2, IVec2};
use std::collections::{HashMap, VecDeque};

// Cut is relative to the original terrain: a native cliff isn't a bank
// built by the solver. Limit the added grade to 90%, including diagonals.
const MAX_CUT: f64 = 4.5;
const GRADE: f64 = 0.9;
const DIAGONAL: f64 = std::f64::consts::SQRT_2;
const DIRECTIONS: [IVec2; 8] = [
    IVec2::X,
    IVec2::NEG_X,
    IVec2::Y,
    IVec2::NEG_Y,
    IVec2::new(1, 1),
    IVec2::new(1, -1),
    IVec2::new(-1, 1),
    IVec2::new(-1, -1),
];

// One sparse, temporary stencil per metre of the corridor. The first
// four links share an edge. A missing neighbour is the uncut exterior.
struct Bank {
    at: IVec2,
    links: [usize; 8],
    native: f64,
    stage: f64,
    edge: f64,
    distance: f64,
    desired: f64,
    cut: f64,
    // Highest incident wet stage, or negative infinity without water.
    bank: f64,
    wet: bool,
    sample: Sample,
}

impl Bank {
    fn neighbours(&self) -> impl Iterator<Item = (usize, f64)> + use<> {
        self.links
            .into_iter()
            .zip([1., 1., 1., 1., DIAGONAL, DIAGONAL, DIAGONAL, DIAGONAL])
    }

    fn fill(&mut self) {
        self.wet = true;
        self.cut = self.cut.max(self.native - self.stage + 0.025);
        self.sample.wetness = (0.65 + 0.18 * (self.sample.discharge_lps * 0.001).sqrt())
            .min(1.)
            .min(0.25 * self.edge as f32);
    }

    fn error(&self, reason: &str) -> String {
        format!(
            "spillway cannot sustain a descending channel: {reason} near [{},{}]",
            self.at.x, self.at.y
        )
    }

    // Grow only across shared edges. A low vertex behind a dry ridge
    // isn't a lake. Reserve room for a narrower spring on steep ground.
    fn flood(points: &mut [Self], source: usize, width: f64) {
        let start = points[source].at;
        let mut stack = vec![source];
        while let Some(i) = stack.pop() {
            let p = &points[i];
            if p.wet {
                continue;
            }
            let d = p.distance;
            let limit = if (p.at - start).length_squared() <= 14 * 14 {
                width.min(1.4)
            } else {
                width
            };
            if d > 0.72
                && (d >= limit
                    || p.sample.depth <= 0.
                    || p.native - p.stage > MAX_CUT - 0.1
                    || p.edge < 2.
                    || p.neighbours()
                        .any(|(j, r)| points[j].native < p.stage.max(p.native - GRADE * r)))
            {
                continue;
            }
            stack.extend_from_slice(&p.links[..4]);
            points[i].fill();
        }
    }

    // Least cut needed to keep every wet point submerged. Spread that
    // minimum outwards in cones. If it would put a bank below adjacent
    // water, include that vertex at its own section stage and repeat.
    // Cuts only increase, each cell can join the flood at most once.
    fn constrain(points: &mut [Self], source: usize) -> Result<(), String> {
        let mut queue: VecDeque<_> = points
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.wet.then_some(i))
            .collect();
        let mut queued: Vec<_> = points.iter().map(|p| p.wet).collect();
        while let Some(i) = queue.pop_front() {
            queued[i] = false;
            let p = &points[i];
            if p.cut > MAX_CUT {
                return Err(p.error("cut exceeds 4.5 m"));
            }
            if p.wet && p.edge < 1.42 {
                return Err(p.error("water would escape over the bank"));
            }
            let cut = p.cut;
            let stage = if p.wet { p.stage } else { f64::NEG_INFINITY };
            for (j, r) in p.neighbours() {
                let n = &mut points[j];
                let old = n.cut;
                n.cut = n.cut.max(cut - GRADE * r);
                n.bank = n.bank.max(stage);
                if !n.wet && n.native - n.cut < n.bank {
                    n.fill();
                } else if n.cut == old {
                    continue;
                }
                if !queued[j] {
                    queued[j] = true;
                    queue.push_back(j);
                }
            }
        }
        // Diagonal containment must not introduce corner-only islands.
        let mut seen = vec![false; points.len()];
        queue.push_back(source);
        while let Some(i) = queue.pop_front() {
            if !seen[i] && points[i].wet {
                seen[i] = true;
                queue.extend(&points[i].links[..4]);
            }
        }
        for (i, p) in points.iter().enumerate() {
            if p.wet && !seen[i] {
                return Err(p.error("disconnected bank"));
            }
        }
        Ok(())
    }

    // Fit the sculpted channel between the minimum cut and the highest
    // neighbouring stage. A second relaxation (cones in the other
    // direction) takes the greatest grade-limited cut below this target.
    fn finish(points: &mut [Self]) -> Result<(), String> {
        // Blend the preferred cuts across bends. Count edge-sharing wet
        // corners to ramp the signed depth through zero between samples
        // on diagonal shores. Never reshape the centreline facets here.
        let targets: Vec<_> = points
            .iter()
            .map(|p| {
                let axial = p.links[..4].iter().filter(|&&i| points[i].wet).count() as f64;
                let average = 0.5 * p.desired
                    + 0.0625 * p.links.iter().map(|&i| points[i].desired).sum::<f64>();
                if p.wet {
                    if axial < 4. && p.distance > DIAGONAL {
                        average.min(p.native - p.stage + (0.16 * (axial - 1.)).max(0.04))
                    } else {
                        p.desired
                    }
                } else {
                    p.desired + (average - p.desired) * smooth(p.edge - 2.)
                }
            })
            .collect();
        for (p, target) in points.iter_mut().zip(targets) {
            let edge = p.edge;
            let bank = if p.wet { MAX_CUT } else { p.native - p.bank };
            let cap = bank.min(edge_limit(edge));
            if p.cut > cap + TOLERANCE {
                return Err(p.error("bank too steep at the edge"));
            }
            p.cut = target.max(p.cut).min(cap).max(0.);
        }
        let mut queue: VecDeque<_> = (0..points.len()).collect();
        let mut queued = vec![true; points.len()];
        while let Some(i) = queue.pop_front() {
            queued[i] = false;
            let p = &points[i];
            let (cut, damp) = (p.cut, p.sample.wetness);
            for (j, r) in p.neighbours() {
                let n = &mut points[j];
                let limit = cut + GRADE * r;
                // Moisture travels up to four metres from actual water,
                // never from a hypothetical extension behind a ridge.
                let moisture = damp - 0.25 * r as f32;
                if n.cut > limit || n.sample.wetness < moisture {
                    n.cut = n.cut.min(limit);
                    n.sample.wetness = n.sample.wetness.max(moisture);
                    if !queued[j] {
                        queued[j] = true;
                        queue.push_back(j);
                    }
                }
            }
        }
        Ok(())
    }
}

pub(super) fn neighbours(p: IVec2) -> impl Iterator<Item = IVec2> {
    DIRECTIONS.into_iter().map(move |d| p + d)
}

pub(super) fn edge_limit(edge: f64) -> f64 {
    0.10 * edge * edge * (1. + 0.10 * edge)
}

impl River {
    pub(super) fn contain(
        &mut self,
        height: impl Fn(DVec2) -> f64,
        width: f64,
        half: i32,
    ) -> Result<(), String> {
        let mut sections: Vec<_> = self
            .sections()
            .into_iter()
            .filter(|(p, _)| p.abs().max_element() < half)
            .collect();
        sections.sort_unstable_by_key(|(p, _)| (p.y, p.x));
        let index: HashMap<_, _> = sections
            .iter()
            .enumerate()
            .map(|(i, (at, _))| (*at, i))
            .collect();
        let source = index[&self.path[0].at.as_ivec2()];
        let mut points: Vec<_> = sections
            .into_iter()
            .enumerate()
            .map(|(k, (at, (d, i, t)))| {
                let p = at.as_dvec2();
                let native = height(p);
                let mut bed = native as f32;
                let sample = self.channel(p, &mut bed, i, t, d);
                Bank {
                    at,
                    links: DIRECTIONS.map(|v| index.get(&(at + v)).copied().unwrap_or(k)),
                    native,
                    stage: self.path[i].between(self.path[i + 1], t).head,
                    distance: d,
                    edge: (MARGIN - d).min(f64::from(half - at.abs().max_element())),
                    desired: (native - f64::from(bed)).min(MAX_CUT),
                    cut: 0.,
                    bank: f64::NEG_INFINITY,
                    wet: false,
                    sample,
                }
            })
            .collect();
        Bank::flood(&mut points, source, width);
        Bank::constrain(&mut points, source)?;
        Bank::finish(&mut points)?;
        for p in &points {
            let mut sample = p.sample;
            let bed = (p.native - p.cut) as f32;
            // A dry corner can touch several wet triangles. Extend the
            // lowest incident stage into the bank as a *negative* depth.
            // Thus both clipping and barycentric queries are convex
            // combinations bounded above by each face's wet stages.
            let stage = if p.wet {
                p.stage
            } else {
                p.links
                    .iter()
                    .map(|&j| &points[j])
                    .filter(|n| n.wet)
                    .map(|n| n.stage)
                    .fold(p.stage, f64::min)
            };
            sample.depth = (stage - f64::from(bed)) as f32;
            if p.wet {
                let surface = f64::from(bed) + f64::from(sample.depth);
                if sample.depth <= 0.
                    || (surface - p.stage).abs() > TOLERANCE
                    || surface > self.path[0].head + TOLERANCE
                {
                    return Err(p.error("invalid spillway stage"));
                }
            } else {
                if p.bank.is_finite() && p.distance > DIAGONAL {
                    let axial = p.links[..4].iter().filter(|&&i| points[i].wet).count();
                    sample.depth = sample.depth.min(-(0.16 * (3. - axial as f32)).max(0.025));
                } else {
                    sample.depth = sample.depth.min(0.);
                }
            }
            self.corridor.insert((p.at.y, p.at.x), (bed, sample));
        }
        Ok(())
    }
}
