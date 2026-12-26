//! Fit two short frontages independently to dry land. A graded strip
//! carries the cart road between them, straight or around a corner.
use super::{Recipe, Street};
use crate::{Bench, Command, Incline, Session, Side, Step, World, terrain::Field};
use glam::{DVec2, IVec2};

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub bank: Street,
    pub gate: Street,
    pub bench: Bench,
    /// The straight line between the parcels, from the lower one's edge.
    line: [IVec2; 2],
}

impl Layout {
    /// Grade each recipe wall line with the frontage where the survey still
    /// reaches it at the frontage level, so that the line can stand. A line
    /// gives up a metre at a time from its far end, then its near end.
    pub fn walled(mut self, field: &Field, recipe: &Recipe) -> Self {
        let Some(mut incline) = self.bench.incline else {
            return self;
        };
        let [mut min, mut max] = incline.inland.map(IVec2::from);
        for wall in recipe.walls.iter() {
            for wall in wall.shortened() {
                let Some([a, b]) = wall.footprint(|[x, z]| self.gate.at(x, z)) else {
                    continue;
                };
                let walled = Bench::rect([min.min(a).to_array(), max.max(b).to_array()]);
                let bench = Bench {
                    incline: Some(Incline {
                        inland: [walled.min, walled.max],
                        ..incline
                    }),
                    ..self.bench
                };
                if Survey::fits(field, walled, incline.heights[1]) && bench.fits(field.plan) {
                    [min, max] = [min.min(a), max.max(b)];
                    break;
                }
            }
        }
        incline.inland = [min.to_array(), max.to_array()];
        self.bench.incline = Some(incline);
        self
    }

    /// The roads between the parcels: the cart road up the ramp, and, where
    /// a step parts them, the footway straight up its stairs. Both run from
    /// street to street, so each still leads through with the other closed.
    pub fn approach(self, recipe: &Recipe) -> Vec<Command> {
        let incline = self.bench.incline.unwrap();
        let axis = Axis::of(&self);
        let [toe, crest] = incline.ends.map(IVec2::from);
        let mut cart = vec![self.bank.at(0, Street::YARD)];
        if !axis.on_bank {
            cart.push(self.bank.at(0, 2));
        }
        let mut roads = Vec::new();
        if incline.step.is_some() {
            // Leave the axis before the steps and return to it above them.
            let [low, high] = axis.lanes();
            let aside = axis.offset(toe);
            let [foot, brow] = [low, high].map(|row| axis.at(0, row));
            cart.push(foot);
            let mut walk = cart.clone();
            walk.extend([brow, self.gate.at(0, 4)]);
            walk.dedup();
            roads.push((super::STAIRS, walk));
            cart.extend([axis.at(aside, low), toe, crest]);
            cart.extend([axis.at(aside, high), brow]);
        } else {
            cart.extend([toe, crest]);
        }
        cart.push(self.gate.at(0, 4));
        cart.dedup();
        roads.insert(0, (super::RAMP, cart));
        let stairs = recipe.terrace.map(|t| crate::DeckPlan {
            kit: t.stairs.to_owned(),
        });
        roads
            .into_iter()
            .map(|(id, points)| Command::Road {
                id: id.into(),
                level: Some("native".into()),
                points: points
                    .into_iter()
                    .map(|p| p.as_dvec2().to_array())
                    .collect(),
                deck: stairs.clone().filter(|_| id == super::STAIRS),
                earthwork: None,
            })
            .collect()
    }
}

/// The line between two parcels, in rows from the lower one's edge inland
/// and metres to its side.
#[derive(Clone, Copy)]
struct Axis {
    toe: IVec2,
    inland: IVec2,
    /// Rows from the lower parcel's edge to the upper one's.
    run: i32,
    /// Whether the street in each parcel runs along the axis. If it does,
    /// the cart road turns aside on that parcel, else on the ground between.
    on_bank: bool,
    on_gate: bool,
}

/// Rows a cart needs beside its lane to turn onto the ramp.
const TURN: i32 = 2;
/// Clear ground between a flight and whatever passes its foot.
const CLEAR: f64 = 1.5;

impl Axis {
    fn of(layout: &Layout) -> Self {
        let [toe, crest] = layout.line;
        let inland = (crest - toe).signum();
        Self {
            toe,
            inland,
            run: (crest - toe).dot(inland),
            on_bank: layout.bank.right.dot(inland) == 0,
            on_gate: layout.gate.right.dot(inland) == 0,
        }
    }

    fn at(self, aside: i32, row: i32) -> IVec2 {
        self.toe + self.inland * row + self.inland.perp() * aside
    }

    fn offset(self, p: IVec2) -> i32 {
        (p - self.toe).dot(self.inland.perp())
    }

    fn rect(self, aside: [i32; 2], rows: [i32; 2]) -> [[i32; 2]; 2] {
        let (a, b) = (self.at(aside[0], rows[0]), self.at(aside[1], rows[1]));
        [a.min(b).to_array(), a.max(b).to_array()]
    }

    /// The rows where the cart road crosses to the ramp and back.
    fn lanes(self) -> [i32; 2] {
        [
            if self.on_bank { -1 } else { 1 },
            if self.on_gate {
                self.run + 1
            } else {
                self.run - 1
            },
        ]
    }

    /// The rows the ramp may climb between.
    fn climb(self) -> [i32; 2] {
        [
            if self.on_bank { 0 } else { TURN },
            if self.on_gate {
                self.run
            } else {
                self.run - TURN
            },
        ]
    }
}

impl Layout {
    /// Gather the fall between the parcels into one walled step with a
    /// flight on the axis, and set the cart road's ramp aside. The widest
    /// wall that the ground takes wins, then the one that moves the least
    /// earth. A fall too low for the wall's kit, or ground that takes
    /// neither, keeps the straight ramp.
    pub fn terraced(self, world: &World, recipe: &Recipe) -> Self {
        let field = world.relief.as_ref().unwrap();
        let (Some(plan), Some(incline)) = (recipe.terrace, self.bench.incline) else {
            return self;
        };
        let kit = plan.wall.kit();
        let (_, stairs) = crate::DeckPlan::steps(plan.stairs).expect("a named kit was loaded");
        let axis = Axis::of(&self);
        let [datum, level] = incline.heights.map(f64::from);
        if level - datum < kit.min_step {
            return self;
        }
        let Some(far) = Survey::new(field, Bench::rect(incline.inland)) else {
            return self;
        };
        let ([low, high], [from, to]) = (axis.lanes(), axis.climb());
        // The ramp keeps its strip and a metre of wall clear of the flight.
        let ramps: Vec<_> = [6, 7, 8]
            .into_iter()
            .flat_map(|a| [a, -a])
            .filter_map(|aside| {
                let mut slopes = Slopes {
                    low: -0.095,
                    high: 0.095,
                };
                (0..=to - from)
                    .all(|k| slopes.extend(field, axis.at(aside, from + k), axis.inland, k, datum))
                    .then_some(())?;
                let run = f64::from(to - from);
                let y = far.level(level, datum + slopes.low * run, datum + slopes.high * run)?;
                (to > from && y - datum >= kit.min_step).then_some((aside, y))
            })
            .collect();
        let mut trials = Vec::new();
        for wide in (4..=10).rev() {
            for &(aside, y) in &ramps {
                let flight = stairs.run(y - datum);
                // The flight's foot stays clear of the cart lane or street.
                let first = (f64::from(low.max(0)) + CLEAR + flight).ceil() as i32;
                for brow in first..=to.min(high) - 2 {
                    let way = aside.signum();
                    // Out to the ramp's strip, or past it where the lane
                    // crosses this level on the way to it.
                    let side = |crosses: bool| {
                        let end = way * (aside.abs() + if crosses { 2 } else { -3 });
                        [end.min(-way * wide), end.max(-way * wide)]
                    };
                    let step = Step {
                        foot: axis.rect(side(!axis.on_bank), [-3, brow - 1]),
                        brow: axis.rect(side(!axis.on_gate), [brow, axis.run + 3]),
                        wall: plan.wall,
                    };
                    let bench = Bench {
                        incline: Some(Incline {
                            ends: [from, to].map(|row| axis.at(aside, row).to_array()),
                            heights: [datum as f32, y as f32],
                            step: Some(step),
                            ..incline
                        }),
                        ..self.bench
                    };
                    if !bench.fits(field.plan) {
                        continue;
                    }
                    let cost = |rect, y| {
                        let s = Survey::new(field, Bench::rect(rect))?;
                        s.level(y, y, y).map(|_| s.cut(y) * s.count)
                    };
                    if let (Some(a), Some(b)) = (cost(step.foot, datum), cost(step.brow, y)) {
                        trials.push((wide, a + b, Self { bench, ..self }));
                    }
                }
            }
        }
        trials.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.total_cmp(&b.1)));
        // The world has the last word: its own road rules judge both roads.
        (trials.into_iter().take(8))
            .map(|(.., layout)| layout)
            .find(|layout| layout.stands(world, recipe))
            .unwrap_or(self)
    }

    fn stands(&self, world: &World, recipe: &Recipe) -> bool {
        let mut trial = Session {
            world: world.clone(),
            ..Default::default()
        };
        let relief = trial.world.relief.as_mut().unwrap();
        relief.grade(self.bench).is_ok()
            && (self.approach(recipe).into_iter()).all(|road| trial.execute(road).is_ok())
    }
}

// Survey the footprint and one dry ring. The limiting samples bound
// the range of possible levels; the mean minimises squared earthwork.
pub(super) struct Survey {
    low: f64,
    high: f64,
    mean: f64,
    squares: f64,
    count: f64,
}

impl Survey {
    pub fn fits(field: &Field, parcel: Bench, y: f32) -> bool {
        Self::new(field, parcel).is_some_and(|s| s.low <= f64::from(y) && s.high >= f64::from(y))
    }
    fn new(field: &Field, parcel: Bench) -> Option<Self> {
        if !parcel.fits(field.plan) {
            return None;
        }
        let (mut low, mut high, mut sum, mut squares, mut n) =
            (f64::NEG_INFINITY, f64::INFINITY, 0., 0., 0.);
        for z in parcel.min[1] - 1..=parcel.max[1] + 1 {
            for x in parcel.min[0] - 1..=parcel.max[0] + 1 {
                let h = dry(field, DVec2::new(x.into(), z.into()))?;
                low = low.max(h - 3.);
                high = high.min(h + 3.);
                if low > high {
                    return None;
                }
                sum += h;
                squares += h * h;
                n += 1.;
            }
        }
        Some(Self {
            low,
            high,
            mean: sum / n,
            squares: squares / n,
            count: n,
        })
    }

    fn level(&self, wanted: f64, lo: f64, hi: f64) -> Option<f64> {
        let (a, b) = (self.low.max(lo), self.high.min(hi));
        (a <= b).then(|| wanted.clamp(a, b))
    }

    fn cut(&self, h: f64) -> f64 {
        self.squares - 2. * h * self.mean + h * h
    }
}

fn dry(field: &Field, p: DVec2) -> Option<f64> {
    let (h, w) = field.grid.sample(p);
    (w?.depth <= 0.).then_some(f64::from(h))
}

impl Street {
    fn facing(center: IVec2, forward: IVec2, extension: i32) -> Self {
        let right = -forward.perp();
        let doors = match right {
            IVec2::X => [Side::West, Side::East],
            IVec2::Y => [Side::North, Side::South],
            IVec2::NEG_X => [Side::East, Side::West],
            _ => [Side::South, Side::North],
        };
        Self {
            center,
            right,
            doors,
            extension,
        }
    }

    fn yard(self, half: i32, start: i32, end: i32) -> Bench {
        let (a, b) = (self.at(-half, start), self.at(half, end));
        Bench::rect([a.min(b).to_array(), a.max(b).to_array()])
    }
}

// Precomputed O(1) wet prefix sum and coarse 8x8 min/max relief blocks over
// the heightfield so `Layout::survey` rejects invalid pads before running
// `Survey::new`'s exact row-major accumulation loop.
struct SurveyIndex<'a> {
    origin: [i32; 2],
    stride: usize,
    wet_prefix: Vec<u32>,
    block_cols: usize,
    block_rows: usize,
    block_minmax: Vec<(f32, f32)>,
    field: &'a Field,
}

impl<'a> SurveyIndex<'a> {
    const BLOCK: usize = 8;

    fn new(field: &'a Field) -> Self {
        let grid = &field.grid;
        let (origin_v, stride) = grid.extent();
        let origin = [origin_v.x as i32, origin_v.y as i32];
        let water = grid.water.as_ref().expect("riverside survey needs water");
        let p_stride = stride + 1;
        let mut wet_prefix = vec![0u32; p_stride * p_stride];
        let block_cols = stride.div_ceil(Self::BLOCK);
        let block_rows = stride.div_ceil(Self::BLOCK);
        let mut block_minmax = vec![(f32::INFINITY, f32::NEG_INFINITY); block_cols * block_rows];
        for z in 0..stride {
            let mut row_wet = 0u32;
            let bz = z / Self::BLOCK;
            let b_row = bz * block_cols;
            let prev_row = z * p_stride;
            let cur_row = (z + 1) * p_stride;
            let g_row = z * stride;
            for x in 0..stride {
                let idx = g_row + x;
                row_wet += u32::from(water[idx].depth > 0.);
                wet_prefix[cur_row + x + 1] = wet_prefix[prev_row + x + 1] + row_wet;
                let h = grid.vertex(idx).y;
                let b = &mut block_minmax[b_row + x / Self::BLOCK];
                b.0 = b.0.min(h);
                b.1 = b.1.max(h);
            }
        }
        Self {
            origin,
            stride,
            wet_prefix,
            block_cols,
            block_rows,
            block_minmax,
            field,
        }
    }

    fn wet_in(&self, x0: usize, z0: usize, x1: usize, z1: usize) -> bool {
        let p = self.stride + 1;
        let sum = self.wet_prefix[(z1 + 1) * p + (x1 + 1)] + self.wet_prefix[z0 * p + x0]
            - self.wet_prefix[z0 * p + (x1 + 1)]
            - self.wet_prefix[(z1 + 1) * p + x0];
        sum > 0
    }

    /// Conservative O(1) relief rejection using strictly contained 8x8 blocks.
    fn relief_too_high(&self, x0: usize, z0: usize, x1: usize, z1: usize) -> bool {
        let bx0 = x0.div_ceil(Self::BLOCK);
        let bz0 = z0.div_ceil(Self::BLOCK);
        let bx1 = (x1 + 1) / Self::BLOCK;
        let bz1 = (z1 + 1) / Self::BLOCK;
        if bx0 >= bx1 || bz0 >= bz1 || bx1 > self.block_cols || bz1 > self.block_rows {
            return false;
        }
        let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
        for bz in bz0..bz1 {
            let row = bz * self.block_cols;
            for bx in bx0..bx1 {
                let (bmin, bmax) = self.block_minmax[row + bx];
                lo = lo.min(bmin);
                hi = hi.max(bmax);
            }
        }
        f64::from(hi) - 3. > f64::from(lo) + 3.
    }

    fn survey(&self, parcel: Bench) -> Option<Survey> {
        if !parcel.fits(self.field.plan) {
            return None;
        }
        let max_i = self.stride as i32 - 1;
        let rx0 = parcel.min[0] - 1 - self.origin[0];
        let rx1 = parcel.max[0] + 1 - self.origin[0];
        let rz0 = parcel.min[1] - 1 - self.origin[1];
        let rz1 = parcel.max[1] + 1 - self.origin[1];
        let cx0 = rx0.clamp(0, max_i) as usize;
        let cx1 = rx1.clamp(0, max_i) as usize;
        let cz0 = rz0.clamp(0, max_i) as usize;
        let cz1 = rz1.clamp(0, max_i) as usize;
        if rx0 <= max_i
            && rx1 >= 0
            && rz0 <= max_i
            && rz1 >= 0
            && (self.wet_in(cx0, cz0, cx1, cz1) || self.relief_too_high(cx0, cz0, cx1, cz1))
        {
            return None;
        }
        Survey::new(self.field, parcel)
    }

    fn fits(&self, parcel: Bench, y: f32) -> bool {
        self.survey(parcel)
            .is_some_and(|s| s.low <= f64::from(y) && s.high >= f64::from(y))
    }
}

impl Layout {
    // Keep the cheapest inland connection for each bank position. Its
    // orientation and offset determine which reach a crossing could use.
    pub fn survey(world: &World, recipe: &Recipe) -> Vec<Self> {
        use rayon::prelude::*;
        let field = world.relief.as_ref().unwrap();
        let grid = &field.grid;
        let water_samples = grid.water.as_ref().unwrap();
        let index = SurveyIndex::new(field);
        let extension = Street::extension(recipe.homes);
        let wet_vertices: Vec<usize> = water_samples
            .iter()
            .enumerate()
            .filter_map(|(i, sample)| {
                (sample.depth > 0. && sample.current.length() >= 0.1).then_some(i)
            })
            .collect();
        let eval = |&i: &usize| -> Vec<(f64, Self)> {
            let sample = water_samples[i];
            let p = grid.vertex(i);
            let surface = f64::from(p.y + sample.depth);
            let water = IVec2::new(p.x as i32, p.z as i32);
            if !world
                .calm_reach((water - 5).to_array(), (water + 5).to_array())
                .is_ok_and(|r| r.wet_samples >= 12 && r.first_over_limit.is_none())
            {
                return Vec::new();
            }
            let mut local = Vec::new();
            // The wheel faces the first wet sample. A short race can
            // reach a few metres farther if the shoreline is irregular.
            for forward in [IVec2::Y, IVec2::NEG_X, IVec2::NEG_Y, IVec2::X] {
                for reach in 7..=if extension == 0 { 7 } else { 11 } {
                    let center = water - 5 * forward.perp() - (6 + reach) * forward;
                    let bank = Street::facing(center, forward, extension);
                    if let Some((cost, plan)) = bank.fit(&index, recipe, surface) {
                        local.push((cost + f64::from(reach - 7) * 0.35, plan));
                    }
                }
            }
            local
        };
        // Collect per-vertex results in exact vertex order so ties break identically.
        let per_vertex: Vec<Vec<(f64, Self)>> = match crate::workers::pool().ok().flatten() {
            Some(pool) => pool.install(|| wet_vertices.par_iter().map(eval).collect()),
            None => wet_vertices.iter().map(eval).collect(),
        };
        let mut choices: Vec<(f64, Self)> = per_vertex.into_iter().flatten().collect();
        choices.sort_by(|a, b| a.0.total_cmp(&b.0));
        choices.into_iter().map(|(_, site)| site).collect()
    }
}

impl Street {
    fn fit(self, index: &SurveyIndex<'_>, recipe: &Recipe, surface: f64) -> Option<(f64, Layout)> {
        let field = index.field;
        // The street's gates must fit the map. Any other line is fitted to
        // the ground after the layout, or left out.
        let walls_fit = |gate: Self| {
            (recipe.walls.iter())
                .filter(|w| !w.openings.is_empty())
                .all(|w| w.fits(recipe.side, |[x, z]| gate.at(x, z).to_array()))
        };
        // A short street fits on one pad. With a second pair of
        // houses or more, survey the gate and its frontage separately.
        if self.extension == 0 {
            let bench = self.bench();
            let near = index.survey(bench)?;
            near.level(0., 0., 0.)?;
            return (walls_fit(self) && (-0.75..=0.).contains(&surface)).then_some((
                near.cut(0.) + surface * surface,
                Layout {
                    bank: self,
                    gate: self,
                    bench,
                    line: [self.center; 2],
                },
            ));
        }
        let bench = self.yard(10, 1, 11);
        let near = index.survey(bench)?;
        let datum = near.level(0., surface, surface + 0.75)?;
        let roomy = self.yard(12, 1, 11);
        let wide = recipe.wings > 0 && index.fits(roomy, datum as f32);
        let forward = self.right.perp();
        let mut best = None;
        for way in [forward, self.right, -self.right] {
            let bench = if wide && way == forward { roomy } else { bench };
            let toe = if way == forward {
                self.at(0, 1)
            } else {
                self.at(0, 2) - 10 * way
            };
            let mut slopes = Slopes {
                low: -0.095,
                high: 0.095,
            };
            for run in 0..=50 {
                let top = toe - run * way;
                if !slopes.extend(field, top, way, run, datum) {
                    break;
                }
                if run < 6 || run % 2 != 0 {
                    continue;
                }
                for along in [way, way.perp(), -way.perp()] {
                    let (gate, pad) = self.frontage(top, way, along);
                    if !walls_fit(gate) {
                        continue;
                    }
                    let Some(far) = index.survey(pad) else {
                        continue;
                    };
                    let Some(y) = slopes.height(&far, datum, run) else {
                        continue;
                    };
                    // Grade the recipe's wall lines with the frontage where
                    // the same level reaches them, so they stand on it.
                    let incline = Incline {
                        inland: [pad.min, pad.max],
                        ends: [toe.to_array(), top.to_array()],
                        heights: [datum as f32, y as f32],
                        step: None,
                    };
                    let bench = Bench {
                        incline: Some(incline),
                        ..bench
                    };
                    let cost = far.cut(y) + f64::from(run) * 0.025;
                    if best.as_ref().is_none_or(|(c, _)| cost < *c) && bench.fits(field.plan) {
                        best = Some((
                            cost,
                            Layout {
                                bank: self,
                                gate,
                                bench,
                                line: [toe, top],
                            },
                        ));
                    }
                }
            }
        }
        best.map(|(cost, plan)| (cost + near.cut(datum) + (surface - datum).powi(2), plan))
    }

    fn frontage(self, top: IVec2, way: IVec2, along: IVec2) -> (Self, Bench) {
        let (center, width, end) = if along == way {
            (top - 5 * way, 12, 5)
        } else {
            (top - 11 * way - 4 * along, 11, 6)
        };
        let gate = Self::facing(center, along, self.extension);
        (
            gate,
            gate.yard(width, -Self::YARD - self.extension - 1, end),
        )
    }
}

// Each metre of a straight approach narrows the possible grades for
// every longer road on this heading. Stop as soon as none remain.
struct Slopes {
    low: f64,
    high: f64,
}

impl Slopes {
    fn extend(&mut self, field: &Field, at: IVec2, way: IVec2, run: i32, datum: f64) -> bool {
        for x in -3..=3 {
            let Some(h) = dry(field, (at + way.perp() * x).as_dvec2()) else {
                return false;
            };
            if run == 0 {
                if (h - datum).abs() > 3. {
                    return false;
                }
                continue;
            }
            self.low = self.low.max((h - datum - 3.) / f64::from(run));
            self.high = self.high.min((h - datum + 3.) / f64::from(run));
            if self.low > self.high {
                return false;
            }
        }
        true
    }

    fn height(&self, pad: &Survey, datum: f64, run: i32) -> Option<f64> {
        let preferred = if (pad.mean - datum).abs() < 0.2 {
            datum
        } else {
            pad.mean
        };
        pad.level(
            preferred,
            datum + self.low * f64::from(run),
            datum + self.high * f64::from(run),
        )
    }
}
