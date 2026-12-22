//! Fit two short frontages independently to dry land. A graded strip
//! carries the cart road between them, straight or around a corner.
use super::{Recipe, Street};
use crate::{Bench, Incline, Side, World, terrain::Field};
use glam::{DVec2, IVec2};

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub bank: Street,
    pub gate: Street,
    pub bench: Bench,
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

    pub fn approach(self) -> Vec<[f64; 2]> {
        let [toe, crest] = self.bench.incline.unwrap().ends.map(IVec2::from);
        let mut points = vec![self.bank.at(0, Street::YARD)];
        if (toe - self.bank.center).dot(self.bank.right) != 0 {
            points.push(self.bank.at(0, 2));
        }
        points.extend([toe, crest, self.gate.at(0, 4)]);
        points
            .into_iter()
            .map(|p| p.as_dvec2().to_array())
            .collect()
    }
}

// Survey the footprint and one dry ring. The limiting samples bound
// the range of possible levels; the mean minimises squared earthwork.
pub(super) struct Survey {
    low: f64,
    high: f64,
    mean: f64,
    squares: f64,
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

impl Layout {
    // Keep the cheapest inland connection for each bank position. Its
    // orientation and offset determine which reach a crossing could use.
    pub fn survey(world: &World, recipe: &Recipe) -> Vec<Self> {
        let field = world.relief.as_ref().unwrap();
        let grid = &field.grid;
        let mut choices = Vec::new();
        let extension = Street::extension(recipe.homes);
        for (i, sample) in grid.water.as_ref().unwrap().iter().enumerate() {
            if sample.depth <= 0. || sample.current.length() < 0.1 {
                continue;
            }
            let p = grid.vertex(i);
            let surface = f64::from(p.y + sample.depth);
            let water = IVec2::new(p.x as i32, p.z as i32);
            if !world
                .calm_reach((water - 5).to_array(), (water + 5).to_array())
                .is_ok_and(|r| r.wet_samples >= 12 && r.first_over_limit.is_none())
            {
                continue;
            }
            // The wheel faces the first wet sample. A short race can
            // reach a few metres farther if the shoreline is irregular.
            for forward in [IVec2::Y, IVec2::NEG_X, IVec2::NEG_Y, IVec2::X] {
                for reach in 7..=if extension == 0 { 7 } else { 11 } {
                    let center = water - 5 * forward.perp() - (6 + reach) * forward;
                    let bank = Street::facing(center, forward, extension);
                    if let Some((cost, plan)) = bank.fit(field, recipe, surface) {
                        choices.push((cost + f64::from(reach - 7) * 0.35, plan));
                    }
                }
            }
        }
        choices.sort_by(|a, b| a.0.total_cmp(&b.0));
        choices.into_iter().map(|(_, site)| site).collect()
    }
}

impl Street {
    fn fit(self, field: &Field, recipe: &Recipe, surface: f64) -> Option<(f64, Layout)> {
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
            let near = Survey::new(field, bench)?;
            near.level(0., 0., 0.)?;
            return (walls_fit(self) && (-0.75..=0.).contains(&surface)).then_some((
                near.cut(0.) + surface * surface,
                Layout {
                    bank: self,
                    gate: self,
                    bench,
                },
            ));
        }
        let bench = self.yard(10, 1, 11);
        let near = Survey::new(field, bench)?;
        let datum = near.level(0., surface, surface + 0.75)?;
        let roomy = self.yard(12, 1, 11);
        let wide = recipe.wings > 0 && Survey::fits(field, roomy, datum as f32);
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
                    let Some(far) = Survey::new(field, pad) else {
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
