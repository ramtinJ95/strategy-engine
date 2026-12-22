//! Kit comparisons: every entry of a kit registry built side by side on
//! plain ground. A registry says what its entries are; nothing here knows
//! one kit from another, so an entry added to its asset file stands here.
use crate::{Command, DeckPlan, Hydrology, Recipe, Relief, Session, Side, Site, barrier, kit};
use glam::DVec2;

/// One entry as a registry offers it, before it has a place.
pub(crate) struct Variant {
    /// What a player calls it.
    pub name: String,
    /// What its kit states, as a label and a value.
    pub facts: Vec<(&'static str, String)>,
}

/// An entry built on the ground: a site or road of this id.
#[derive(Debug)]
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
    for (line, (side, edge)) in lines.iter().zip(LINES) {
        // The view opens from the east, where left on screen is south.
        let mut z = (0.5 * width(line)).round();
        for item in line {
            let half = item.size * 0.5;
            let x = match edge {
                0 => ((STRIP[0] + half.x) / item.snap).ceil() * item.snap,
                _ => ((STRIP[1] - half.x) / item.snap).floor() * item.snap,
            };
            let mut at = DVec2::new(side * x, (z - half.y - 0.5 * GAP).round());
            // Let a deep one on the next line along pass first.
            let meets = |at: DVec2, e: &Exhibit| {
                ((at - e.at).abs() - (item.size + e.size) * 0.5).max_element() < CLEAR
            };
            while exhibits.iter().any(|e| meets(at, e)) {
                at.y -= 1.;
            }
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

fn buildings() -> Result<Vec<Standing>, String> {
    let kit = kit::kit()?;
    let mut items = Vec::new();
    for archetype in crate::Archetype::ALL {
        for (variant, site) in kit.variants(archetype, Side::East)? {
            let roof = site.construction.map(|c| c.roof);
            items.push(Standing {
                group: format!("{archetype:?} {roof:?}"),
                variant,
                size: site.size,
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
    let variants = barrier::variants();
    Ok((variants.into_iter())
        .map(|(kit, top, variant)| {
            let sample = kit.sample();
            let long = sample.arms[0] + sample.arms[1];
            Standing {
                group: kit.name().into(),
                variant,
                size: DVec2::new(sample.across, long.into()),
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

/// Low river lands to try in turn, as peak and age: banks too steep for one
/// kit or too soft for another refuse it.
const LANDS: [(f32, f32); 4] = [(5., 8.), (3., 0.), (4., 4.), (8., 8.)];

/// Crossings need what they cross, so each is laid on the first line across
/// this land that its kit accepts, close to the others but clear of them.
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
    let mut session = Session {
        world: recipe.build()?,
        ..Default::default()
    };
    let land = Command::Terrain {
        relief: Relief {
            peak,
            age,
            half_pass: LEVEL,
            ..recipe.highland_relief()
        },
        hydrology: recipe.hydrology.ok_or("crossings need a river")?,
    };
    session.execute(land.clone())?;
    let mut layers = vec![land];
    let mut exhibits: Vec<Exhibit> = Vec::new();
    for (kit, variant) in DeckPlan::variants() {
        let field = session.world.relief.as_ref().ok_or("river needs relief")?;
        let near = exhibits.last().map_or(DVec2::ZERO, |e| e.at);
        let clear = |[a, b]: &[DVec2; 2]| {
            let at = a.midpoint(*b);
            exhibits.iter().all(|e| {
                (at - e.at).abs().max_element() > 0.5 * (a.distance(*b) + e.size.max_element())
            })
        };
        let mut lines = field.crossing_lines(kit)?;
        lines.retain(clear);
        lines.sort_by(|a, b| {
            let far = |l: &[DVec2; 2]| l[0].midpoint(l[1]).distance_squared(near);
            far(a).total_cmp(&far(b))
        });
        let id = format!("kit{}", exhibits.len() + 1);
        let road = |line: &[DVec2; 2]| Command::Road {
            id: id.clone(),
            level: Some("native".into()),
            points: line.map(|p| p.to_array()).to_vec(),
            earthwork: None,
            deck: Some(DeckPlan { kit: kit.into() }),
        };
        let line = lines
            .into_iter()
            .take(1500)
            .find(|line| session.execute(road(line)).is_ok())
            .ok_or_else(|| format!("no line here takes {}", variant.name))?;
        layers.push(road(&line));
        let [a, b] = line;
        exhibits.push(Exhibit {
            id,
            name: variant.name,
            facts: variant.facts,
            at: a.midpoint(b),
            size: (a - b).abs().max(DVec2::splat(4.)),
        });
    }
    Ok(Showcase {
        recipe,
        layers,
        exhibits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kit_in_a_registry_stands_in_its_comparison_with_room_round_it() {
        let check = |registry: Registry, least: usize| {
            let start = std::time::Instant::now();
            let show = registry.build().unwrap();
            assert!(show.exhibits.len() >= least, "{registry:?}");
            for (i, a) in show.exhibits.iter().enumerate() {
                println!("{registry:?} {} {:?} {:?}", a.name, a.at, a.size);
                assert!(!a.facts.is_empty(), "{}", a.name);
                for b in &show.exhibits[..i] {
                    assert_ne!(a.name, b.name);
                    let apart = (a.at - b.at).abs() - (a.size + b.size) * 0.5;
                    assert!(apart.max_element() > 0., "{} meets {}", a.name, b.name);
                }
            }
            println!("{registry:?} laid out {:?}", start.elapsed());
            show.bake().unwrap();
            println!("{registry:?} baked {:?}", start.elapsed());
        };
        std::thread::scope(|s| {
            s.spawn(|| check(Registry::Buildings, crate::Archetype::ALL.len()));
            s.spawn(|| check(Registry::Barriers, barrier::kit_names().count()));
            s.spawn(|| check(Registry::Crossings, DeckPlan::variants().count()));
        });
    }
}
