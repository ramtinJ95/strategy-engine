//! Kit comparisons: every entry of a kit registry built side by side on
//! plain ground. A registry says what its entries are; nothing here knows
//! one kit from another, so an entry added to its asset file stands here.
use crate::{
    Bench, Command, DeckPlan, Hydrology, Incline, Masonry, Recipe, Relief, Session, Side, Site,
    Step,
    barrier::{self, KitName, Top},
    kit,
    spatial::Bounds,
    terrain::CART_GRADE,
};
use glam::{DVec2, IVec2};

pub(crate) use crate::basis::Variant;

/// An entry built on the ground: a site or road of this id.
#[derive(Clone, Debug)]
pub(crate) struct Exhibit {
    pub id: String,
    pub name: String,
    pub facts: Vec<(&'static str, String)>,
    pub at: DVec2,
    /// The ground it covers, in metres along x and z.
    pub size: DVec2,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Registry {
    Buildings,
    Barriers,
    Crossings,
}

/// The scene to bake and what stands in it.
pub(crate) struct Showcase {
    pub recipe: Recipe,
    pub layers: Vec<Command>,
    pub exhibits: Vec<Exhibit>,
}

const SIDE: u16 = 192;
/// The pass leaves level ground this far from its middle on both sides, and
/// plots keep clear of its road and of the rise beyond.
const LEVEL: u8 = 18;
const STRIP: [f64; 2] = [2.5, 16.];
/// Lines along z, nearest the opening view first: which side of the road,
/// and whether along the road or along the strip's far edge.
const LINES: [(f64, usize); 4] = [(1., 1), (1., 0), (-1., 0), (-1., 1)];
/// Free ground between neighbours on a line.
const GAP: f64 = 4.;
/// Clear ground plots need between them.
const CLEAR: f64 = 1.5;
/// The longest line that still reads in one view.
const WIDE: f64 = 72.;

impl Showcase {
    /// Build it on ground of its own. Only roads need routes; doors here
    /// lead nowhere.
    pub fn bake(&self) -> Result<crate::regions::Land, String> {
        let road = |layer: &Command| matches!(layer, Command::Road { .. });
        crate::regions::Land::bake(self.recipe, &self.layers, self.layers.iter().any(road))
    }
}

impl Registry {
    pub fn build(self) -> Result<Showcase, String> {
        match self {
            Self::Buildings => standing(buildings()?),
            Self::Barriers => standing(barriers()?),
            Self::Crossings => crossings(),
        }
    }
}

/// A variant that stands on level ground: its size along z and x, and the
/// command that builds it round a centre.
struct Standing {
    /// Variants of one group keep to one line.
    group: String,
    variant: Variant,
    size: DVec2,
    /// The ground it takes about its centre, with what stands out of its walls.
    takes: Bounds,
    /// Its centre lies on this grid.
    snap: f64,
    lay: Box<dyn Fn(String, DVec2) -> Command>,
}

fn ground(hydrology: Option<Hydrology>) -> Recipe {
    Recipe {
        landscape: crate::Landscape::Highlands,
        side: SIDE,
        homes: 0,
        trees: 0,
        rocks: 0,
        hydrology,
        ..Default::default()
    }
}

/// Lay the groups on as few lines as keep the block in one view.
fn standing(items: Vec<Standing>) -> Result<Showcase, String> {
    let width = |items: &[&Standing]| items.iter().map(|i| i.size.y + GAP).sum::<f64>();
    let items: Vec<_> = items.iter().collect();
    let groups: Vec<_> = items.chunk_by(|a, b| a.group == b.group).collect();
    let widest = groups.iter().map(|g| width(g)).fold(0., f64::max);
    // Shelves: a group starts the next line when it no longer fits.
    let shelves = |limit: f64| {
        let mut lines: Vec<Vec<&Standing>> = vec![vec![]];
        let mut used = 0.;
        for group in &groups {
            if used + width(group) > limit {
                lines.push(vec![]);
                used = 0.;
            }
            used += width(group);
            lines.last_mut().unwrap().extend(*group);
        }
        lines.retain(|line| !line.is_empty());
        lines
    };
    let mut limit = widest.max(WIDE);
    let mut lines = shelves(limit);
    while lines.len() > LINES.len() {
        limit += 1.;
        lines = shelves(limit);
    }
    // Then no line longer than that number of lines needs.
    while limit > widest && shelves(limit - 1.).len() == lines.len() {
        limit -= 1.;
        lines = shelves(limit);
    }
    let recipe = ground(None);
    let mut layers = vec![Command::Relief {
        plan: Relief {
            peak: *Relief::PEAK.start(),
            half_pass: LEVEL,
            ..recipe.highland_relief()
        },
    }];
    let mut exhibits: Vec<Exhibit> = Vec::new();
    let mut taken: Vec<Bounds> = Vec::new();
    for (line, (side, edge)) in lines.iter().zip(LINES) {
        // The view opens from the east, where left on screen is south.
        let mut z = (0.5 * width(line)).round();
        for item in line {
            let half = item.size * 0.5;
            // How far it reaches towards the road and away from it.
            let Bounds { min, max } = item.takes;
            let (near, far) = if side > 0. {
                (-min.x, max.x)
            } else {
                (max.x, -min.x)
            };
            let x = match edge {
                0 => ((STRIP[0] + near) / item.snap).ceil() * item.snap,
                _ => ((STRIP[1] - far) / item.snap).floor() * item.snap,
            };
            let mut at = DVec2::new(side * x, (z - half.y - 0.5 * GAP).round());
            // Let a deep one on the next line along pass first.
            let meets = |at: DVec2, t: &Bounds| {
                (at + min - t.max).max(t.min - at - max).max_element() < CLEAR
            };
            while taken.iter().any(|t| meets(at, t)) {
                at.y -= 1.;
            }
            taken.push(Bounds {
                min: at + min,
                max: at + max,
            });
            z = at.y - half.y - 0.5 * GAP;
            let id = format!("kit{}", exhibits.len() + 1);
            layers.push((item.lay)(id.clone(), at));
            exhibits.push(Exhibit {
                id,
                name: item.variant.name.clone(),
                facts: item.variant.facts.clone(),
                at,
                size: item.size,
            });
        }
    }
    Ok(Showcase {
        recipe,
        layers,
        exhibits,
    })
}

/// Ground given about `centre` instead of the origin.
fn about(Bounds { min, max }: Bounds, centre: DVec2) -> Bounds {
    Bounds {
        min: min - centre,
        max: max - centre,
    }
}

fn buildings() -> Result<Vec<Standing>, String> {
    let kit = kit::kit()?;
    let mut items = Vec::new();
    for archetype in crate::Archetype::all() {
        for (variant, site) in kit.variants(archetype, Side::East)? {
            let roof = site.construction.map(|c| c.roof);
            items.push(Standing {
                group: format!("{archetype:?} {roof:?}"),
                variant,
                size: site.size,
                takes: about(site.padded(0.).local, site.center),
                snap: 0.5,
                lay: Box::new(move |id, center| Command::Site {
                    id,
                    site: Site {
                        center,
                        ..site.clone()
                    },
                }),
            });
        }
    }
    Ok(items)
}

fn barriers() -> Result<Vec<Standing>, String> {
    let variants = barrier_variants();
    Ok((variants.into_iter())
        .map(|(kit, top, variant)| {
            let sample = kit.sample();
            let long = sample.arms[0] + sample.arms[1];
            let size = DVec2::new(sample.across, long.into());
            Standing {
                group: kit.name().into(),
                variant,
                size,
                takes: Bounds {
                    min: size * -0.5,
                    max: size * 0.5,
                },
                snap: 1.,
                lay: Box::new(move |id, at| {
                    let at = at.as_ivec2();
                    let south = at.y + long / 2;
                    let tower = south - sample.arms[0];
                    Command::Wall {
                        id,
                        points: [[at.x, south], [at.x, tower], [at.x, tower - sample.arms[1]]],
                        openings: vec![[at.x, tower - sample.gate]],
                        kit: kit.name().into(),
                        top: Some(top),
                    }
                }),
            }
        })
        .collect())
}

/// Every kit under every top its tower takes, and what the kit states.
fn barrier_variants() -> Vec<(KitName, Top, Variant)> {
    let named = barrier::kit_names().map(|name| KitName::named(name).expect("a listed kit"));
    let each = named.flat_map(|kit| Top::ALL.map(|top| (kit, top)));
    each.map(|(name, top)| {
        let kit = name.kit();
        let word = format!("{top:?}").to_lowercase();
        let [shortest, longest] = kit.panel.length;
        let slopes = match kit.seating {
            None => "level ground only".to_owned(),
            Some(barrier::Seating::Steps { fall }) => format!("in steps · {fall} m under a piece"),
            Some(barrier::Seating::Follows { slope, fall, .. }) => {
                format!("up to {:.0}% · {fall} m under a tower", slope * 100.)
            }
        };
        let mut facts = vec![("Slopes", slopes)];
        if let Some(barrier::Seating::Follows { bow, .. }) = kit.seating {
            facts.push(("Bumps", format!("{bow} m off an even slope")));
        }
        let gate = match kit.seating {
            None => String::new(),
            Some(_) => format!(" · {} m of fall", kit.opening.rise),
        };
        facts.extend([
            (
                "Panels",
                format!(
                    "{shortest}–{longest} m long · {:.1} m thick",
                    kit.panel.thickness
                ),
            ),
            (
                "Tower",
                format!("{0:.1} × {0:.1} m · {word}", kit.tower.size),
            ),
            (
                "Gate",
                format!(
                    "{:.1} m wide · {:.1} m deep{gate}",
                    kit.opening.width, kit.opening.depth
                ),
            ),
        ]);
        let mut label = name.name().to_owned();
        label[..1].make_ascii_uppercase();
        let variant = Variant {
            name: format!("{label}, {word} tower"),
            facts,
        };
        (name, top, variant)
    })
    .collect()
}

/// Low river lands to try in turn, as peak and age: banks too steep for one
/// kit or too soft for another refuse it.
const LANDS: [(f32, f32); 4] = [(5., 8.), (3., 0.), (4., 4.), (8., 8.)];

/// Crossings need what they cross, so each is laid on a line across this land
/// that its kit accepts, close to the others but clear of them.
fn crossings() -> Result<Showcase, String> {
    let mut refused = String::new();
    for (peak, age) in LANDS {
        match crossings_on(peak, age) {
            Ok(show) => return Ok(show),
            Err(e) => refused = e,
        }
    }
    Err(refused)
}

fn crossings_on(peak: f32, age: f32) -> Result<Showcase, String> {
    let Command::Generate { recipe: valley } =
        serde_json::from_str(include_str!("../scenes/river.jsonl"))
            .map_err(|e| format!("bundled river: {e}"))?
    else {
        return Err("bundled river requires a generate command".into());
    };
    let recipe = Recipe {
        seed: valley.seed,
        ..ground(valley.hydrology)
    };
    let hydrology = recipe.hydrology.ok_or("crossings need a river")?;
    let land = |bench| Command::Terrain {
        relief: Relief {
            peak,
            age,
            half_pass: LEVEL,
            ..recipe.highland_relief()
        },
        hydrology,
        bench,
    };
    let mut river = Crossings::new(recipe, land(None))?;
    let (climbs, spans): (Vec<_>, _) =
        DeckPlan::variants().partition(|(kit, _)| DeckPlan::steps(kit).is_ok());
    for (kit, variant) in spans {
        river.lay(kit, variant)?;
    }
    if !climbs.is_empty() {
        // Flights climb between level parcels, as in the valley. A natural
        // bank keeps sloping under their landings.
        let run = climbs
            .iter()
            .filter_map(|(kit, _)| DeckPlan::steps(kit).ok())
            .map(|(_, steps)| steps.run(RISE))
            .fold(0., f64::max);
        let (spanned, layers) = (river.session.world, river.layers);
        let mut refused = "no ground here takes a terrace".to_owned();
        let wall = valley.terrace.ok_or("the valley has no terrace")?.wall;
        river = terraces(&spanned, &river.exhibits, climbs.len() as i32, run, wall)?
            .into_iter()
            .take(12)
            .find_map(|bench| {
                let mut trial = Crossings {
                    session: Session {
                        world: spanned.clone(),
                        ..Default::default()
                    },
                    layers: layers.clone(),
                    exhibits: river.exhibits.clone(),
                };
                let ground = land(Some(bench));
                trial.layers[0] = ground.clone();
                let made = trial.session.execute(ground).map(|_| ());
                made.and_then(|_| climbs.iter().try_for_each(|(k, v)| trial.lay(k, v.clone())))
                    .map_err(|e| refused = e)
                    .is_ok()
                    .then_some(trial)
            })
            .ok_or(refused)?;
    }
    Ok(Showcase {
        recipe,
        layers: river.layers,
        exhibits: river.exhibits,
    })
}

/// Crossings laid one after another on one land.
struct Crossings {
    session: Session,
    layers: Vec<Command>,
    exhibits: Vec<Exhibit>,
}

impl Crossings {
    fn new(recipe: Recipe, land: Command) -> Result<Self, String> {
        let mut session = Session {
            world: recipe.build()?,
            ..Default::default()
        };
        session.execute(land.clone())?;
        Ok(Self {
            session,
            layers: vec![land],
            exhibits: Vec::new(),
        })
    }

    /// Lay a kit on the line nearest the last that it accepts. A flight's
    /// landings also need level ground; a bridge judges its own seats.
    fn lay(&mut self, kit: &str, variant: Variant) -> Result<(), String> {
        let field = (self.session.world.relief.as_ref()).ok_or("river needs relief")?;
        let near = self.exhibits.last().map_or(DVec2::ZERO, |e| e.at);
        let clear = |[a, b]: &[DVec2; 2]| {
            let at = a.midpoint(*b);
            self.exhibits.iter().all(|e| {
                (at - e.at).abs().max_element() > 0.5 * (a.distance(*b) + e.size.max_element())
            })
        };
        // The ground under a flight and its landings, on metre vertices, is
        // the level at its foot or the one at its brow.
        let stepped = |[a, b]: &[DVec2; 2]| {
            let (way, side) = ((b - a).normalize(), (b - a).normalize().perp() * 2.);
            let ends = [a, b].map(|p| field.height(*p));
            (0..=a.distance(*b) as i32)
                .map(|s| a + way * f64::from(s))
                .flat_map(|p| [p - side, p, p + side])
                .all(|p| (ends.iter()).any(|y| (field.height(p) - y).abs() < 0.05))
        };
        let flight = DeckPlan::steps(kit).is_ok();
        let mut lines = field.crossing_lines(kit)?;
        lines.retain(|line| clear(line) && (!flight || stepped(line)));
        // Near the last, and no longer than it needs to be.
        let cost = |[a, b]: &[DVec2; 2]| a.midpoint(*b).distance(near) + a.distance(*b);
        lines.sort_by(|a, b| cost(a).total_cmp(&cost(b)));
        let id = format!("kit{}", self.exhibits.len() + 1);
        let road = |line: &[DVec2; 2]| Command::Road {
            id: id.clone(),
            level: Some("native".into()),
            points: line.map(|p| p.to_array()).to_vec(),
            earthwork: None,
            deck: Some(DeckPlan { kit: kit.into() }),
        };
        let [a, b] = (lines.into_iter().take(1500))
            .find(|line| self.session.execute(road(line)).is_ok())
            .ok_or_else(|| format!("no line here takes {}", variant.name))?;
        self.layers.push(road(&[a, b]));
        self.exhibits.push(Exhibit {
            id,
            name: variant.name,
            facts: variant.facts,
            at: a.midpoint(b),
            size: (a - b).abs().max(DVec2::splat(4.)),
        });
        Ok(())
    }
}

/// How far a terrace's flights climb.
const RISE: f64 = 1.36;
/// Terrace wall along the brow for each flight.
const FLIGHT: i32 = 10;

/// Terraces this land could take beside the exhibits, best first: two level
/// parcels parted by one walled step, and the ramp that joins them. The best
/// moves little earth and stands near.
fn terraces(
    world: &crate::World,
    exhibits: &[Exhibit],
    flights: i32,
    run: f64,
    wall: Masonry,
) -> Result<Vec<Bench>, String> {
    let field = world.relief.as_ref().ok_or("a terrace needs relief")?;
    let near = exhibits.last().map_or(DVec2::ZERO, |e| e.at);
    let ramp = (RISE / (0.95 * CART_GRADE)).ceil() as i32;
    let brow = (ramp + run.ceil() as i32) / 2;
    let (left, aside) = (4 - FLIGHT * flights, 6);
    let half = i32::from(SIDE) / 2;
    let mut found = Vec::new();
    for inland in [IVec2::X, IVec2::Y, IVec2::NEG_X, IVec2::NEG_Y] {
        for (x, z) in (-half..half)
            .step_by(3)
            .flat_map(|x| (-half..half).step_by(3).map(move |z| (x, z)))
        {
            let at = |u: i32, row: i32| IVec2::new(x, z) + inland * row + inland.perp() * u;
            let rect = |us: [i32; 2], rows: [i32; 2]| {
                let (a, b) = (at(us[0], rows[0]), at(us[1], rows[1]));
                [a.min(b).to_array(), a.max(b).to_array()]
            };
            let [min, max] = rect([left, aside + 2], [-4, 0]);
            let mut incline = Incline {
                inland: rect([left, aside + 2], [ramp, ramp + 4]),
                ends: [at(aside, 0).to_array(), at(aside, ramp).to_array()],
                heights: [0., RISE as f32],
                step: Some(Step {
                    foot: rect([left, aside - 3], [-3, brow - 1]),
                    brow: rect([left, aside - 3], [brow, ramp + 3]),
                    wall,
                }),
            };
            let bench = |incline| Bench {
                min,
                max,
                landing: None,
                incline: Some(incline),
            };
            let [a, b] = [at(left, -4), at(aside + 2, ramp + 4)].map(|p| p.as_dvec2());
            let (centre, size) = (a.midpoint(b), (a - b).abs());
            let free = exhibits
                .iter()
                .all(|e| ((centre - e.at).abs() - (size + e.size) * 0.5).max_element() > 4.);
            if !free || !bench(incline).fits(field.plan) {
                continue;
            }
            // What the ground stands above the plan's lower level.
            let over: Option<Vec<f64>> = (-4..=ramp + 4)
                .step_by(2)
                .flat_map(|row| (left..=aside + 2).step_by(2).map(move |u| (u, row)))
                .map(|(u, row)| {
                    let raised = if u > aside - 3 {
                        f64::from(row.clamp(0, ramp)) / f64::from(ramp)
                    } else {
                        f64::from(u8::from(row >= brow))
                    };
                    let p = at(u, row).as_dvec2();
                    let (height, water) = field.grid.sample(p);
                    let dry = water.is_none_or(|w| w.depth <= 0.);
                    dry.then(|| f64::from(height) - raised * RISE)
                })
                .collect();
            let Some(over) = over else { continue };
            let mean = over.iter().sum::<f64>() / over.len() as f64;
            let moved = over.iter().map(|h| (h - mean).powi(2)).sum::<f64>() / over.len() as f64;
            incline.heights = [mean as f32, (mean + RISE) as f32];
            // A metre of earth is worth fifty metres of walking.
            found.push((moved.sqrt() + centre.distance(near) / 50., bench(incline)));
        }
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(found.into_iter().map(|f| f.1).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kit_in_a_registry_stands_in_its_comparison_with_room_round_it() {
        let check = |registry: Registry, least: usize| {
            let show = registry.build().unwrap();
            assert!(show.exhibits.len() >= least, "{registry:?}");
            for (i, a) in show.exhibits.iter().enumerate() {
                assert!(!a.facts.is_empty(), "{}", a.name);
                for b in &show.exhibits[..i] {
                    assert_ne!(a.name, b.name);
                    let apart = (a.at - b.at).abs() - (a.size + b.size) * 0.5;
                    assert!(apart.max_element() > 0., "{} meets {}", a.name, b.name);
                }
            }
            show.bake().unwrap();
            // Flights stood on a slope with their landings half buried.
            let mut session = Session {
                world: show.recipe.build().unwrap(),
                ..Default::default()
            };
            for layer in &show.layers {
                session.execute(layer.clone()).unwrap();
            }
            let field = session.world.relief.as_ref().unwrap();
            for deck in field.decks.iter().filter(|d| d.is_steps()) {
                let way = (deck.b - deck.a).normalize();
                let ends = [
                    (deck.a, -way, deck.top(0.)),
                    (deck.b, way, deck.top(deck.len())),
                ];
                for (end, out, y) in ends {
                    for side in [-1.5, 0., 1.5] {
                        let off = field.height(end + out * 1.4 + way.perp() * side) - y;
                        assert!(off.abs() < 0.1, "a landing lies {off:.2} m off the ground");
                    }
                }
            }
        };
        std::thread::scope(|s| {
            s.spawn(|| check(Registry::Buildings, crate::Archetype::all().len()));
            s.spawn(|| check(Registry::Barriers, barrier::kit_names().count()));
            s.spawn(|| check(Registry::Crossings, DeckPlan::variants().count()));
        });
    }
}
