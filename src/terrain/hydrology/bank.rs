//! Reconcile the proposed bed with the fitted water stages on the 1 m lattice.
use super::{Bed, MARGIN, River, Sample, TOLERANCE, Work, smooth};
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
#[derive(Clone, Copy)]
struct Bank {
    at: IVec2,
    links: [usize; 8],
    native: f64,
    slope: f64,
    stage: f64,
    along: f64,
    segment: usize,
    t: f64,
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

pub(super) fn capacity_radius(along: f64) -> f64 {
    2.2 + 0.7 * (1. - smooth(along / 13.))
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

    // The same constraint applies to minimum cuts and optional
    // widening. Return whether this dry point became part of the bed.
    fn spread(&mut self, cut: f64, slope: f64, r: f64, stage: f64) -> bool {
        self.cut = self.cut.max(cut - grade(slope, self.slope, r));
        self.bank = self.bank.max(stage);
        if !self.wet && self.native - self.cut < self.bank - 1e-10 {
            self.fill();
            return true;
        }
        false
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
                if n.spread(cut, slope, r, stage) {
                    work.flood()?;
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
        Self::connected(points, source, work)
    }

    fn connected(points: &[Self], source: usize, work: &mut Work) -> Result<(), String> {
        let mut queue = VecDeque::new();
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

    // A broad nominal section can be almost dry after shoulder
    // relaxation. Reserve depth *before* that relaxation, in order
    // from the thread outwards. A target is optional: if its cone
    // leaves the supported corridor, undo just this cone and try a
    // smaller increment. No particular shape proves capacity; the
    // integral on the published facets is the final arbiter.
    fn capacity(
        points: &mut [Self],
        length: f64,
        terminal: f64,
        bed: Bed,
        work: &mut Work,
    ) -> Result<(), String> {
        let mut order: Vec<_> = (0..points.len())
            .filter(|&i| points[i].distance < 2.85)
            .collect();
        order.sort_by(|&a, &b| points[a].distance.total_cmp(&points[b].distance));
        let mut queue = VecDeque::new();
        let mut undo = Vec::new();
        for start in order {
            let p = &points[start];
            let rate = (f64::from(p.sample.discharge_lps) * 0.001).max(1.35);
            let radius = capacity_radius(p.along);
            if !p.wet && rate < 3. && p.distance > 1.4 && p.along < 12. && length > 30. {
                continue;
            }
            if p.distance > radius
                || p.along > 12. && !p.wet && p.distance > (0.87 + 0.16 * rate).min(2.15)
            {
                continue;
            }
            // Empirical metre targets, not velocity estimates. Keep
            // some depth on a one-metre grid even at low discharges;
            // both ends usually lose more of their design width.
            let floor = 0.05 + 0.075 * (1. - smooth((rate - 2.) / 3.));
            let outlet = 1. - smooth((length - p.along - 10.) / 6.);
            let spring = 1. - smooth(p.along / 14.);
            let mut peak = floor + (0.132 + 0.028 * outlet) * rate + 0.11 * rate * spring;
            if let Bed::Deepen(at) = bed {
                peak += 0.20 * (1. - smooth(p.at.as_dvec2().distance(at) / 4.));
            }
            let target =
                (p.native - p.stage + peak * (1. - smooth(p.distance / radius))).min(MAX_CUT);
            if p.cut >= target || p.stage == terminal {
                continue;
            }
            // Admissible cones form a prefix: cut, flooding and all
            // grade constraints are monotone in the target. Keep the
            // last feasible cone and extend it in place. At most five
            // trials, including the optimistic full-width one.
            let choices = [
                0.015, 0.045, 0.09, 0.16, 0.23, 0.31, 0.42, 0.54, 0.68, 0.83, 1.,
            ];
            let base = p.cut;
            let aim = |frac: f64| base + (target - base) * frac;
            let mut lo =
                choices.partition_point(|&f| !p.wet && aim(f) < p.native - p.stage + 0.025);
            let mut hi = choices.len();
            let mut mid = hi - 1;
            while lo < hi {
                let aim = aim(choices[mid]);
                undo.push((start, points[start]));
                points[start].cut = aim;
                points[start].fill();
                queue.push_back(start);
                let mut ok = true;
                while let Some(i) = queue.pop_front() {
                    work.relax()?;
                    let p = points[i];
                    let cap = MAX_CUT.min(if p.edge == 3. && p.margin == 3. {
                        edge_limit(2.) + 0.9
                    } else {
                        edge_limit(p.edge)
                    });
                    if undo.len() > 512
                        || p.cut > cap
                        || p.wet && p.margin < 2.
                        || !p.wet && p.native - p.cut < terminal
                        || p.wet && p.distance > 4. && p.stage > 0. && p.along > 10.
                    {
                        ok = false;
                        break;
                    }
                    for (j, r) in p.neighbours() {
                        let n = &mut points[j];
                        let old = *n;
                        let stage = if p.wet { p.stage } else { f64::NEG_INFINITY };
                        let filled = n.spread(p.cut, p.slope, r, stage);
                        if n.cut == old.cut && n.bank == old.bank {
                            continue;
                        }
                        undo.push((j, old));
                        if filled {
                            work.flood()?;
                        } else if n.cut == old.cut {
                            continue;
                        }
                        queue.push_back(j);
                    }
                }
                if ok {
                    undo.clear();
                    lo = mid + 1;
                } else {
                    for (i, p) in undo.drain(..).rev() {
                        points[i] = p;
                    }
                    queue.clear();
                    hi = mid;
                }
                mid = (lo + hi) / 2;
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
        work.walk(points.len())?;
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
                let course = path[b].at - path[a].at;
                let travel = (n.at - p.at).as_dvec2().dot(course.normalize_or_zero());
                // The distance along a bend is the intervening arc, not
                // the chord. A shelf on the inside cannot borrow a far
                // reach's fall. Limit compression more at the outer bank.
                let bend = if p.distance.max(n.distance) > 2.5 {
                    1.75
                } else {
                    2.5
                };
                if step > 0.03
                    && (travel <= 0.05 * r
                        || span > bend * r && step > grade * r + 0.03
                        || step > grade * span + TOLERANCE)
                {
                    return Err(p.error("unconnected channel sections"));
                }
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
                if flat && (r == 1. || !n.flat)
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
                let reason = if !p.wet && p.native - p.cut + TOLERANCE < terminal {
                    "no low terminal basin fits on the outer flank"
                } else if p.at.abs().max_element() >= work.side as i32 / 2 - 3 {
                    // margin measures missing corridor rows, not the map frame.
                    "bank too steep at the edge"
                } else {
                    "bank too steep for corridor taper"
                };
                return Err(p.error(reason));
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
        &mut self,
        height: &impl Fn(DVec2) -> f64,
        half: i32,
        pass: i32,
        work: &mut Work,
    ) -> Result<HashMap<IVec2, (f64, usize, f64)>, String> {
        let mut sections = self.sections(work)?;
        // One classification before any discharge-dependent cut.
        // A submerged lattice seed can be off the mathematical
        // centreline; either is evidence for the entire flat run.
        self.lakes.fill(false);

        let mut seeds: Vec<_> = sections
            .iter()
            .filter_map(|(&at, &(d, i, t))| {
                (d < 2.
                    && self.path[i].head == self.path[i + 1].head
                    && height(at.as_dvec2()) < self.path[i].head)
                    .then_some((at, i, t))
            })
            .collect();
        for &(_, i, _) in &seeds {
            self.lakes[i] = true;
        }
        let mut start = 0;
        for run in self.path.chunk_by(|a, b| a.head == b.head) {
            let group = &mut self.lakes[start..start + run.len()];
            if group.iter().any(|b| *b)
                || run.len() > 1 && run.iter().any(|s| height(s.at) < s.head)
            {
                group.fill(true);
            }
            start += run.len();
        }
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

    // The moving cross-section ends at the fitted width, even when
    // containment floods a wider apron. Trace out from the thalweg;
    // a closer reach across a spit cannot feed a bay.
    fn moving(&self, points: &[Bank], arc: &[f64], work: &mut Work) -> Result<Vec<bool>, String> {
        work.walk(points.len())?;
        let mut moving = vec![false; points.len()];
        let mut queue = VecDeque::new();
        let end = self.path.last().unwrap().at;
        let axis = (end - self.path[self.path.len() - 2].at).normalize();
        let mut eligible = vec![false; points.len()];
        for (i, p) in points.iter().enumerate() {
            if !p.wet {
                continue;
            }
            let j = p.segment;
            let s = self.path[j].between(self.path[j + 1], p.t);
            eligible[i] = self.in_section(j, s, p.along, p.distance)
                && (p.along != *arc.last().unwrap() || (p.at.as_dvec2() - end).dot(axis) < 2.);
            if p.distance <= CORE {
                queue.push_back(i);
                moving[i] = true;
            }
        }
        // Inside a hairpin two different normals can claim the same
        // bank cell. The divide belongs to neither through-section.
        let candidates = eligible.clone();
        for (i, p) in points.iter().enumerate() {
            if candidates[i] && !moving[i] {
                let axis = self.tangent(p.segment, p.t);
                eligible[i] = !p.links.iter().any(|&j| {
                    let n = &points[j];
                    candidates[j] && axis.dot(self.tangent(n.segment, n.t)) < 0.
                });
            }
        }
        while let Some(i) = queue.pop_front() {
            work.flood()?;
            let p = &points[i];
            for (j, r) in p.neighbours() {
                let q = &points[j];
                if !eligible[j]
                    || moving[j]
                    || q.distance < p.distance
                    || (p.along - q.along).abs() > 1.5 * r
                {
                    continue;
                }
                if r > 1.
                    && !p.links[..4]
                        .iter()
                        .any(|&k| points[k].wet && q.links[..4].contains(&k))
                {
                    continue;
                }
                moving[j] = true;
                queue.push_back(j);
            }
        }
        Ok(moving)
    }

    // Test the whole four-connected pocket and all eight-way contacts.
    // Stillness is decided before solving any currents. A steep contact
    // can be a cascade, but cannot impound an uncontrolled native bay.
    fn recede(
        &self,
        points: &mut [Bank],
        moving: &[bool],
        source: usize,
        work: &mut Work,
    ) -> Result<(), String> {
        let mut seen = vec![false; points.len()];
        let mut dry = vec![];
        let mut component = vec![];
        for (i, p) in points.iter().enumerate() {
            if seen[i] || moving[i] || !p.wet {
                continue;
            }
            component.clear();
            component.push(i);
            seen[i] = true;
            let mut j = 0;
            let (mut lo, mut hi) = (p.stage, p.stage);
            let mut jump = 0f64;
            let mut grade = 0f64;
            let mut uncontrolled = false;
            while j < component.len() {
                work.flood()?;
                let q = &points[component[j]];
                j += 1;
                lo = lo.min(q.stage);
                hi = hi.max(q.stage);
                uncontrolled |= q.native < q.stage
                    && q.t > 0.
                    && q.t < 1.
                    && self.path[q.segment].head != self.path[q.segment + 1].head;
                for (k, r) in q.neighbours() {
                    let n = &points[k];
                    if !n.wet {
                        continue;
                    }
                    if moving[k] {
                        jump = jump.max((q.stage - n.stage).abs());
                        let a = self.path[n.segment];
                        let b = self.path[n.segment + 1];
                        grade = grade.max((a.head - b.head) / a.at.distance(b.at));
                    } else if r == 1. && !seen[k] {
                        seen[k] = true;
                        component.push(k);
                    }
                }
            }
            if (grade <= 0.3 && (hi - lo).max(jump) > 0.03) || uncontrolled {
                dry.extend_from_slice(&component);
            }
        }
        if dry.is_empty() {
            return Ok(());
        }
        for &i in &dry {
            points[i].wet = false;
            points[i].cut = 0.;
        }
        for i in 0..points.len() {
            if points[i].wet {
                continue;
            }
            points[i].sample.wetness = 0.;
            points[i].bank = points[i]
                .links
                .into_iter()
                .filter(|&j| points[j].wet)
                .map(|j| points[j].stage)
                .fold(f64::NEG_INFINITY, f64::max);
            if points[i].bank > points[i].native + TOLERANCE {
                return Err(points[i].error("uncontained section after bank restoration"));
            }
        }
        Bank::connected(points, source, work)?;
        Bank::verify_sections(points, &self.path, work)?;
        Bank::finish(points, self.path.last().unwrap().head, work)?;
        Ok(())
    }

    pub(super) fn contain(
        &mut self,
        height: impl Fn(DVec2) -> f64,
        half: i32,
        pass: i32,
        bed: Bed,
        work: &mut Work,
    ) -> Result<Option<Vec<super::current::Flow>>, String> {
        let mut sections: Vec<_> = self
            .lake_sections(&height, half, pass, work)?
            .into_iter()
            .filter(|(p, _)| p.abs().max_element() < half && p.x.abs() > pass)
            .collect();
        if matches!(bed, Bed::Lake) && !self.lakes.contains(&true) {
            return Ok(None);
        }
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
                    t,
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
        Bank::capacity(&mut points, *arc.last().unwrap(), terminal, bed, work)?;
        Bank::connected(&points, source, work)?;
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
        let moving = self.moving(&points, &arc, work)?;
        self.recede(&mut points, &moving, source, work)?;
        // A flat may also reach a new pocket during widening. Do
        // not silently promote it to a lake after sizing the bed.
        let mut controls = std::collections::BTreeMap::new();
        for (i, pair) in self.path.windows(2).enumerate() {
            if pair[0].head == pair[1].head {
                controls.insert(pair[0].head.to_bits(), (self.lakes[i], false));
            }
        }
        for p in &points {
            if p.wet
                && p.native < p.stage
                && let Some(control) = controls.get_mut(&p.stage.to_bits())
            {
                control.1 = true;
            }
        }
        if controls.values().any(|&(lake, filled)| lake != filled) {
            return Err("spillway cannot sustain a descending channel: wet pocket disconnected from the controlling sill".into());
        }
        let mut channel = vec![];
        for (i, p) in points.iter().enumerate() {
            let mut sample = p.sample;
            if moving[i] {
                channel.push(super::current::Flow {
                    key: (p.at.y, p.at.x),
                    axis: self.tangent(p.segment, p.t),
                    station: p.segment as f64 + p.t,
                });
            }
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
        Ok(Some(channel))
    }
}

#[test]
fn final_throat_bonus_is_capped_before_trying_smaller_cones() {
    // Isolate one wet spring vertex with no tighter neighbour constraints.
    // 3.95 m to the stage + 0.4759 m ordinary target + 0.20 m exceeds
    // 4.5 m. An uncapped first trial would fail and pick a smaller cut.
    let cut = |bed| {
        let mut points = [Bank {
            at: IVec2::ZERO,
            links: [0; 8],
            native: 4.,
            slope: 0.,
            stage: 0.05,
            along: 0.,
            segment: 0,
            t: 0.,
            flat: false,
            edge: 10.,
            margin: 4.,
            distance: 0.,
            desired: 0.,
            cut: 3.975,
            bank: 0.05,
            wet: true,
            sample: Sample {
                discharge_lps: 1450.,
                ..Sample::default()
            },
        }];
        Bank::capacity(&mut points, 32., -0.06, bed, &mut Work::new(48)).unwrap();
        points[0].cut
    };
    assert!((cut(Bed::Channel) - 4.4259).abs() < 1e-12);
    assert_eq!(cut(Bed::Deepen(DVec2::ZERO)), 4.5);
}
