//! Reconcile the proposed bed with the fitted water stages on the 1 m lattice.
use super::{MARGIN, River, Sample, TOLERANCE, Work, smooth};
use glam::{DVec2, IVec2};
use std::collections::{HashMap, VecDeque};

// Cut is relative to the original terrain: a native cliff isn't a bank
// built by the solver. Limit the added grade to 90%, including diagonals.
pub(super) const MAX_CUT: f64 = 4.5;
pub(super) const CORE: f64 = 0.90;

// Use the steeper of the two native eight-neighbour stencils. Gentle
// ground gets a grassy shoulder. Allow an exposed cut at a cliff.
fn grade(a: f64, b: f64, r: f64) -> f64 {
    r * (0.48 + 0.42 * smooth((a.max(b) - 0.22) / 0.18))
}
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
    slope: f64,
    stage: f64,
    along: f64,
    segment: usize,
    flat: bool,
    edge: f64,
    margin: f64,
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
        self.cut = self
            .cut
            .max(self.native - self.stage + 0.025 * smooth(self.edge.max(self.margin - 1.)));
        self.sample.wetness = (0.65 + 0.18 * (self.sample.discharge_lps * 0.001).sqrt())
            .min(1.)
            .min(0.25 * self.margin as f32);
    }

    fn error(&self, reason: &str) -> String {
        format!(
            "spillway cannot sustain a descending channel: {reason} near [{},{}]",
            self.at.x, self.at.y
        )
    }

    // Grow only across shared edges. A low vertex behind a dry ridge
    // isn't a lake. Reserve room for a narrower spring on steep ground.
    fn flood(points: &mut [Self], source: usize, work: &mut Work) -> Result<(), String> {
        let start = points[source].at;
        let mut stack = vec![source];
        while let Some(i) = stack.pop() {
            work.flood()?;
            let p = &points[i];
            if p.wet {
                continue;
            }
            let d = p.distance;
            let limit = if (p.at - start).length_squared() <= 14 * 14 {
                1.4
            } else {
                8.
            };
            if d > CORE
                && (d >= limit
                    || p.sample.depth <= 0.
                    // Above base level, widening a deep cut risks
                    // opening the channel down the side of the hill.
                    || p.native - p.stage > if p.stage > 0. { 2.5 } else {MAX_CUT - 0.1}
                    || p.edge < 2.
                    || p.margin < 4.
                    || p.neighbours().any(|(j, r)| {
                        points[j].native
                            < p.stage.max(p.native - grade(p.slope, points[j].slope, r))
                    }))
            {
                continue;
            }
            stack.extend_from_slice(&p.links[..4]);
            points[i].fill();
        }
        Ok(())
    }

    // Least cut needed to keep every wet point submerged. Spread that
    // minimum outwards in cones. If it would put a bank below adjacent
    // water, include that vertex at its own section stage and repeat.
    // Cuts only increase, each cell can join the flood at most once.
    fn constrain(points: &mut [Self], source: usize, work: &mut Work) -> Result<(), String> {
        let mut queue: VecDeque<_> = points
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.wet.then_some(i))
            .collect();
        let mut queued: Vec<_> = points.iter().map(|p| p.wet).collect();
        while let Some(i) = queue.pop_front() {
            work.relax()?;
            queued[i] = false;
            let p = &points[i];
            if p.cut > MAX_CUT {
                return Err(p.error("cut exceeds 4.5 m"));
            }
            if p.wet && p.margin < 2. {
                return Err(p.error("water would escape over the bank beyond the fitted corridor"));
            }
            let cut = p.cut;
            let slope = p.slope;
            let stage = if p.wet { p.stage } else { f64::NEG_INFINITY };
            for (j, r) in p.neighbours() {
                let n = &mut points[j];
                let old = n.cut;
                n.cut = n.cut.max(cut - grade(slope, n.slope, r));
                n.bank = n.bank.max(stage);
                if !n.wet && n.native - n.cut < n.bank - 1e-10 {
                    work.flood()?;
                    n.fill();
                    // If the flood just crossed a diagonal saddle, wet
                    // the lower of its two edge-sharing intermediates.
                    if r > 1.
                        && points[i].wet
                        && !points[j].links[..4].iter().any(|&k| points[k].wet)
                    {
                        let cross = points[j].links[..4]
                            .iter()
                            .copied()
                            .filter(|k| points[i].links[..4].contains(k))
                            .min_by(|&a, &b| points[a].native.total_cmp(&points[b].native));
                        if let Some(k) = cross {
                            work.flood()?;
                            points[k].fill();
                            if !queued[k] {
                                queued[k] = true;
                                queue.push_back(k);
                            }
                        }
                    }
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
            work.flood()?;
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

    // Projection onto the path proposes a section; it cannot establish
    // hydraulic connectivity. Start at the thread and walk outwards
    // through wet neighbours on that section. Only a level lake can
    // wrap around a headland or span remote parts of the course.
    fn verify_sections(
        points: &[Self],
        path: &[super::Station],
        work: &mut Work,
    ) -> Result<(), String> {
        let mut reached = vec![false; points.len()];
        let mut queue = VecDeque::new();
        for (i, p) in points.iter().enumerate() {
            if !p.wet {
                continue;
            }
            if p.distance <= CORE {
                queue.push_back(i);
                reached[i] = true;
            }
            for (j, r) in p.neighbours() {
                let n = &points[j];
                let step = p.stage - n.stage;
                if !n.wet || step <= TOLERANCE {
                    continue;
                }
                let span = (p.along - n.along).abs();
                // On an inside bend a metre across two facets can span
                // more than a metre along the thread. Do not join remote
                // turns or let a lateral fall exceed the local rapids.
                // A transported lake level has no local longitudinal
                // slope. Only the actual outlet may shed its head.
                if p.distance >= MARGIN
                    || n.distance >= MARGIN
                    || span > 2. * r + p.distance.min(3.) + n.distance.min(3.)
                {
                    return Err(p.error("overlapping channel sections"));
                }
                let a = p.segment.min(n.segment);
                let b = p.segment.max(n.segment) + 1;
                let grade = path[a..=b]
                    .windows(2)
                    .map(|w| (w[0].head - w[1].head) / w[0].at.distance(w[1].at))
                    .fold(0., f64::max);
                if step > (2. * grade).clamp(0.03, 1.8) * r + TOLERANCE {
                    return Err(p.error("excessive cross-channel fall"));
                }
            }
        }
        while let Some(i) = queue.pop_front() {
            work.flood()?;
            let p = &points[i];
            for (j, r) in p.neighbours() {
                let n = &points[j];
                if !n.wet || reached[j] {
                    continue;
                }
                let flat = (n.stage - p.stage).abs() <= TOLERANCE;
                if flat
                    || (!n.flat && n.distance >= p.distance && (n.along - p.along).abs() <= 1.5 * r)
                {
                    reached[j] = true;
                    queue.push_back(j);
                }
            }
        }
        for (p, ok) in points.iter().zip(reached) {
            if p.wet && !ok {
                return Err(p.error("water disconnected from its section"));
            }
        }
        Ok(())
    }
    // Fit the sculpted channel between the minimum cut and the highest
    // neighbouring stage. A second relaxation (cones in the other
    // direction) takes the greatest grade-limited cut below this target.
    fn finish(points: &mut [Self], terminal: f64, work: &mut Work) -> Result<(), String> {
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
                    let target = p.desired + (average - p.desired) * smooth(p.edge - 2.);
                    // Retain more original ground at convex corners.
                    // Shape the bed before grade limiting, never the
                    // water or its intersection.
                    let shoulder =
                        (0.16 * (3. - axial)).max(0.04) * smooth((p.distance - CORE) / 0.4);
                    target.min(p.native - p.bank - shoulder)
                }
            })
            .collect();
        for (p, target) in points.iter_mut().zip(targets) {
            let edge = p.edge;
            let bank = if p.wet {
                MAX_CUT
            } else {
                p.native - p.bank.max(terminal)
            };
            let support = if p.distance >= MARGIN - 2. && p.margin >= 3. {
                edge.max(p.margin - 1.)
            } else {
                edge
            };
            // A steep outlet may need the full grade on the third row
            // from the frame. The final two rows still taper to zero.
            let cap = bank.min(if edge == 3. && p.margin == 3. {
                edge_limit(2.) + 0.9
            } else {
                edge_limit(support)
            });
            if p.cut > cap + TOLERANCE {
                return Err(p.error("bank too steep at the edge"));
            }
            p.cut = target.max(p.cut).min(cap).max(0.);
        }
        let mut queue: VecDeque<_> = (0..points.len()).collect();
        let mut queued = vec![true; points.len()];
        while let Some(i) = queue.pop_front() {
            work.relax()?;
            queued[i] = false;
            let p = &points[i];
            let (cut, damp) = (p.cut, p.sample.wetness);
            let slope = p.slope;
            for (j, r) in p.neighbours() {
                let n = &mut points[j];
                let limit = cut + grade(slope, n.slope, r);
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
    // Grow a flat from its submerged thread, carrying the sill's head
    // out into its bays. Beyond the carve, a closer but disconnected
    // reach has no claim on the water. Retain the section's flow but
    // not its excavation or current on these distant shores.
    fn lake_sections(
        &self,
        height: &impl Fn(DVec2) -> f64,
        half: i32,
        pass: i32,
        work: &mut Work,
    ) -> Result<HashMap<IVec2, (f64, usize, f64)>, String> {
        let mut sections = self.sections();

        let mut seeds: Vec<_> = sections
            .iter()
            .filter_map(|(&at, &(d, i, t))| {
                (d < 2.
                    && self.path[i].head == self.path[i + 1].head
                    && height(at.as_dvec2()) < self.path[i].head)
                    .then_some((at, i, t))
            })
            .collect();
        seeds.sort_unstable_by_key(|(at, i, _)| (*i, at.y, at.x));
        let mut queue = VecDeque::from(seeds);
        let mut added = Vec::new();
        let mut seen = std::collections::HashSet::new();
        while let Some((at, i, t)) = queue.pop_front() {
            if at.x.abs() <= pass + 3 || at.abs().max_element() >= half - 3 || !seen.insert(at) {
                continue;
            }
            work.flood()?;
            let head = self.path[i].head;
            if height(at.as_dvec2()) >= head {
                continue;
            }
            let section = sections.entry(at).or_insert((MARGIN, i, t));
            let (d, j, u) = *section;
            if self.path[j].between(self.path[j + 1], u).head != head {
                if d <= 3. {
                    continue;
                }
                *section = (MARGIN, i, t);
            }
            if section.0 > MARGIN - 2. {
                added.push((at, section.1, section.2));
                if added.len() > 8192 * (half as usize / 192).max(1) {
                    return Err(
                        "spillway cannot sustain a descending channel: lake footprint too large"
                            .into(),
                    );
                }
            }
            queue.extend(neighbours(at).map(|p| (p, i, t)));
        }
        seen.clear();
        for _ in 0..4 {
            let mut halo = Vec::new();
            for (at, i, t) in added {
                work.flood()?;
                for p in neighbours(at) {
                    if p.x.abs() > pass && p.abs().max_element() < half && seen.insert(p) {
                        sections.entry(p).or_insert((MARGIN, i, t));
                        halo.push((p, i, t));
                    }
                }
            }
            added = halo;
        }
        Ok(sections)
    }

    // Project the station constraints onto the same three bed vertices
    // the query interpolates. Keep the lake floor natural: the outlet
    // must rise out of a depression even though the surface stays level.
    fn thalweg(&self, points: &mut [Bank], index: &HashMap<IVec2, usize>) -> bool {
        let mut low = f64::INFINITY;
        let mut changed = false;
        for (i, s) in self.path.iter().enumerate() {
            let at = s.at.floor();
            let uv = s.at - at;
            let (a, b, off) = if uv.x >= uv.y {
                (uv.x, uv.y, DVec2::X)
            } else {
                (uv.y, uv.x, DVec2::Y)
            };
            let facet = [(at, 1. - a), (at + off, a - b), (at + 1., b)]
                .map(|(p, w)| (index[&p.as_ivec2()], w));
            let mut bed = 0.;
            let mut stage = 0.;
            let mut norm = 0.;
            for (j, w) in facet {
                let p = &points[j];
                bed += w * (p.native - p.cut);
                stage += w * p.stage;
                if p.wet {
                    norm += w * w;
                }
            }
            let pool = self.lakes[i];
            if pool {
                low = f64::INFINITY;
            }
            let delta = bed - (stage - 0.13).min(low + 0.12);
            if delta > 0.0001 && norm > 0. {
                for (j, w) in facet {
                    if points[j].wet {
                        points[j].cut = (points[j].cut + w * delta / norm).min(MAX_CUT);
                    }
                }
                bed -= delta;
                changed = true;
            }
            if !pool {
                low = low.min(bed);
            }
        }
        changed
    }

    pub(super) fn contain(
        &mut self,
        height: impl Fn(DVec2) -> f64,
        half: i32,
        pass: i32,
        work: &mut Work,
    ) -> Result<(), String> {
        let mut sections: Vec<_> = self
            .lake_sections(&height, half, pass, work)?
            .into_iter()
            .filter(|(p, _)| p.abs().max_element() < half && p.x.abs() > pass)
            .collect();
        sections.sort_unstable_by_key(|(p, _)| (p.y, p.x));
        let index: HashMap<_, _> = sections
            .iter()
            .enumerate()
            .map(|(i, (at, _))| (*at, i))
            .collect();
        let source = index[&self.path[0].at.as_ivec2()];
        let mut arc = vec![0.];
        for pair in self.path.windows(2) {
            arc.push(arc.last().unwrap() + pair[0].at.distance(pair[1].at));
        }
        let mut points: Vec<_> = sections
            .into_iter()
            .enumerate()
            .map(|(k, (at, (d, i, t)))| {
                let p = at.as_dvec2();
                let native = height(p);
                let mut bed = native as f32;
                let sample = self.channel(p, &mut bed, i, t, d.min(MARGIN));
                let edge = (MARGIN - d).max(0.).min(f64::from(
                    (half - at.abs().max_element()).min(at.x.abs() - pass),
                ));
                let margin = 4.;
                Bank {
                    at,
                    links: DIRECTIONS.map(|v| index.get(&(at + v)).copied().unwrap_or(k)),
                    native,
                    slope: 0.,
                    stage: self.path[i].between(self.path[i + 1], t).head,
                    along: arc[i] + (arc[i + 1] - arc[i]) * t,
                    segment: i,
                    flat: (self.lakes[i] || d > 3.) && self.path[i].head == self.path[i + 1].head,

                    distance: d,
                    edge,
                    margin,
                    desired: (native - f64::from(bed)).min(MAX_CUT),
                    cut: 0.,
                    bank: f64::NEG_INFINITY,
                    wet: false,
                    sample,
                }
            })
            .collect();
        // Wetness needs four rows of support even where a lake
        // extends beyond the carve. Measure distance to missing rows.
        let mut ring = VecDeque::new();
        for (i, p) in points.iter_mut().enumerate() {
            if p.links.contains(&i) {
                p.margin = 1.;
                ring.push_back(i);
            }
        }
        while let Some(i) = ring.pop_front() {
            work.flood()?;
            let d = points[i].margin + 1.;
            for j in points[i].links {
                if points[j].margin > d {
                    points[j].margin = d;
                    ring.push_back(j);
                }
            }
        }
        for i in 0..points.len() {
            points[i].slope = points[i]
                .neighbours()
                .map(|(j, r)| (points[j].native - points[i].native).abs() / r)
                .fold(0., f64::max);
        }
        Bank::flood(&mut points, source, work)?;

        Bank::constrain(&mut points, source, work)?;
        let terminal = self.path.last().unwrap().head;
        Bank::finish(&mut points, terminal, work)?;
        // Two bounded passes tighten station constraints. check_profile
        // verifies the actual result even if the projections conflict.
        for _ in 0..2 {
            if !self.thalweg(&mut points, &index) {
                break;
            }
            Bank::constrain(&mut points, source, work)?;
            Bank::finish(&mut points, terminal, work)?;
        }
        Bank::verify_sections(&points, &self.path, work)?;
        for p in &points {
            let mut sample = p.sample;
            let bed = (p.native - p.cut) as f32;
            // Store the nearest waterline below the dry bed. Exact
            // intersections use the incident wet endpoint on each edge.
            let stage = if p.wet {
                p.stage
            } else {
                p.bank.min(f64::from(bed))
            };
            sample.depth = if stage.is_finite() {
                (stage - f64::from(bed)) as f32
            } else {
                0.
            };
            if p.wet {
                let surface = f64::from(bed) + f64::from(sample.depth);
                if sample.depth <= 0.
                    || (surface - p.stage).abs() > TOLERANCE
                    || surface > self.path[0].head + TOLERANCE
                {
                    return Err(p.error("invalid spillway stage"));
                }
            }
            self.corridor.insert((p.at.y, p.at.x), (bed, sample));
        }
        Ok(())
    }
}
