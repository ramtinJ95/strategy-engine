//! A small settlement recipe. Output is an ordinary plan, not a second
//! world representation. Regeneration is always an explicit whole-map edit.
use crate::{Command, Landmark, Prop, Session, Side, Site, Terrace, World};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Landscape {
    #[default]
    Hillside,
    Meadow,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Recipe {
    #[schemars(range(max = 4294967295_u32))]
    pub seed: u32,
    pub landscape: Landscape,
    /// Extra houses in addition to the three landmarks (0..4).
    #[schemars(range(max = 4))]
    pub homes: u8,
    /// 0..28.
    #[schemars(range(max = 28))]
    pub trees: u8,
    /// 0..10.
    #[schemars(range(max = 10))]
    pub rocks: u8,
}

impl Default for Recipe {
    fn default() -> Self {
        Self {
            seed: 1,
            landscape: Landscape::Hillside,
            homes: 2,
            trees: 16,
            rocks: 6,
        }
    }
}

// SplitMix64. Freeze the integer stream rather than depending on a library's
// default RNG or on iteration order. Each plot and prop owns a stream.
pub(crate) struct Stream(u64);

impl Stream {
    pub(crate) fn new(seed: u32, slot: u32) -> Self {
        Self((u64::from(seed) << 32) | u64::from(slot))
    }

    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
        (x ^ (x >> 31)) as u32
    }

    pub(crate) fn pick(&mut self, count: u32) -> u32 {
        ((u64::from(self.next()) * u64::from(count)) >> 32) as u32
    }

    fn offset(&mut self, quarters: u32) -> f64 {
        (f64::from(self.pick(quarters * 2 + 1)) - f64::from(quarters)) * 0.25
    }
}

impl Site {
    /// Reroll the superstructure without changing the existing parcel,
    /// entrance, hinge or connection settings.
    pub(crate) fn vary_building(&mut self, seed: u32) -> Result<(), &'static str> {
        if self.door.is_none() {
            return Err("vary requires a building or outdoor prop");
        }
        let mut roll = Stream::new(seed, 0);
        let base = match self.landmark {
            Some(Landmark::Sails) => 38,
            Some(_) => 32,
            None => 27,
        };
        self.asset_seed = Some(seed);
        self.wall_height = Some((base + 2 * roll.pick(7)) as f32 / 10.);
        self.roof_rise = Some((12 + 2 * roll.pick(10)) as f32 / 10.);
        Ok(())
    }
}

impl Recipe {
    pub(crate) fn build(self) -> Result<World, String> {
        if self.homes > 4 || self.trees > 28 || self.rocks > 10 {
            return Err("village supports 0..4 homes, 0..28 trees and 0..10 rocks".into());
        }
        let mut session = Session::default();
        let mut land = Stream::new(self.seed, 0);
        let terrace = (self.landscape == Landscape::Hillside).then(|| Terrace {
            edge_z: -2.5 + land.offset(4),
            stair_x: land.offset(18),
            steps: 7 + land.pick(7),
        });
        if let Some(t) = terrace {
            t.validate()?;
        }
        session.world.terrace = terrace;
        session.world.auto_roads = true;

        // Reserve two rows facing the lane. Place the outer landmarks first
        // in stable slots; a change in tree density cannot reroll a roof.
        let north = terrace.map_or(-1., |t| t.edge_z);
        let south = terrace.map_or(1., |t| t.toe());
        let upper_gap = 3.75 + land.offset(1);
        let lower_gap = 3.75 + land.offset(1);
        let stagger = land.offset(6);
        let upper = 2 + self.homes / 2;
        let lower = 1 + self.homes.div_ceil(2);
        for slot in 0..3 + self.homes {
            let mut plot = Stream::new(self.seed, u32::from(slot) + 1);
            let (id, kit, top, index) = match slot {
                0 => ("bakery".into(), Some(Landmark::TwinStacks), false, 0),
                1 => ("mill".into(), Some(Landmark::Sails), true, upper - 1),
                2 => ("store".into(), Some(Landmark::Lantern), true, 0),
                n => (format!("home{}", n - 2), None, n % 2 == 0, (n - 1) / 2),
            };
            let count = if top { upper } else { lower };
            let spacing = match count {
                4 => 8.5,
                3 => 10.,
                _ => 16.,
            };
            let x = if count == 1 {
                -9.
            } else {
                spacing * (f64::from(index) - f64::from(count - 1) * 0.5)
            };
            let w = if kit.is_some() { 5.75 } else { 4.75 };
            let size = [w + plot.offset(3), 5. + plot.offset(4)];
            let gap = size[1] * 0.5 + plot.offset(1);
            let (mut x, z, mut side) = if top {
                (x + stagger, north - upper_gap - gap, Side::South)
            } else {
                (x - stagger, south + lower_gap + gap, Side::North)
            };
            // End gables look down the street. Keep room for the open
            // leaf, its approach and the next building's setback.
            if kit == Some(Landmark::Sails) {
                x += 2.;
                side = Side::West;
            } else if kit == Some(Landmark::TwinStacks) {
                side = Side::East;
            }
            let mut site = Site::new([x + plot.offset(2), z], size, Some(side));
            site.door_angle = Some(90.);
            site.landmark = kit;
            site.vary_building(plot.next())?;
            session.world.place(id, site)?;
        }

        // Give each level a short main street. The two hillside streets
        // meet the ends of the flight; smaller branches grow automatically.
        let radius = 5.5 + f64::from(self.homes) + land.offset(3);
        let mut street = |name: &str, z: f64| {
            session
                .execute(Command::Road {
                    id: name.into(),
                    points: vec![[-radius, z], [radius, z]],
                })
                .map(|_| ())
        };
        if let Some(t) = terrace {
            let [high, low] = t.landings();
            street("ridge", high.y)?;
            street("market", low.y)?;
        } else {
            street("market", 0.)?;
        }

        // Protect the initial lane, stair approaches and footpaths. Later
        // manual edits use normal routing around the placed objects.
        let snapshot = session.world.snapshot();
        let lanes: Vec<_> = snapshot
            .generated_roads
            .iter()
            .chain(snapshot.paths.values().flatten())
            .cloned()
            .collect();
        for (prefix, count, first) in [("tree", self.trees, 100), ("rock", self.rocks, 200)] {
            for i in 0..count {
                let mut roll = Stream::new(self.seed, first + u32::from(i));
                let (prop, width) = if prefix == "rock" {
                    (Prop::Boulder, 1.75 + roll.offset(3))
                } else if roll.pick(3) == 0 {
                    (Prop::Fir, 2.25 + roll.offset(2))
                } else {
                    (Prop::Oak, 3. + roll.offset(3))
                };
                let mut site = Site::new([0.; 2], [width; 2], None);
                site.prop = Some(prop);
                site.asset_seed = Some(roll.next());
                let id = format!("{prefix}{}", i + 1);
                // Bounded rejection, expanding into the outskirts on dense maps.
                let found = (0..256).any(|attempt| {
                    let extra = (attempt / 16) * 4;
                    site.center = [roll.offset(75 + extra), roll.offset(56 + extra)].into();
                    !lanes.iter().any(|lane| site.blocks(lane))
                        && session.world.check_plot(&id, &site).is_ok()
                });
                if !found {
                    return Err(format!("no clear plot for {id}"));
                }
                session.world.place(id, site)?;
            }
        }
        Ok(session.world)
    }
}
