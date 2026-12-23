//! Settlement recipes. Output is an ordinary plan, not a second
//! world representation. Regenerating the map is an explicit edit; land and
//! water edits re-derive only the generated cover (see `cover`).
use crate::barrier::KitName;
use crate::{Archetype, Command, Landmark, Prop, Session, Side, Site, Terrace, World};
use glam::{DVec2, IVec2};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

mod cover;
mod defences;
mod parcels;
pub(crate) const RAMP: &str = "ramp";
pub use cover::Cover;
/// The through road every Highlands recipe generates.
pub(crate) const PASS: &str = "pass";
pub(crate) const BRIDGE: &str = "bridge";
/// The footway down the step between a terraced valley's parcels.
pub(crate) const STAIRS: &str = "stairs";
pub(crate) const MAX_PLOTS: u8 = 12;
/// The stream that orders generated wings, clear of plot and scatter slots.
const WINGS: u32 = 0x5749_4e47;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Landscape {
    #[default]
    Hillside,
    Meadow,
    /// Meadow layout with resolved wall bays, paired doors and roof sections.
    Street,
    /// Sixteen wards on connected market streets.
    Town,
    /// Rocky ridges around a clear pass, with optional test plots.
    Highlands,
}

impl Landscape {
    pub(crate) fn plot_limit(self) -> u8 {
        if self == Self::Highlands {
            MAX_PLOTS
        } else {
            4
        }
    }

    pub fn scenery_limits(self) -> (u8, u8) {
        match self {
            Self::Town | Self::Highlands => (240, 64),
            Self::Hillside | Self::Meadow | Self::Street => (28, 10),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Siting {
    #[default]
    Pass,
    /// Seek a dry mill street on a calm bank; fall back to the pass if none fits.
    Riverside,
}

impl Siting {
    fn is_pass(&self) -> bool {
        *self == Self::Pass
    }
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Recipe {
    #[schemars(range(max = 4294967295_u32))]
    pub seed: u32,
    pub landscape: Landscape,
    /// Highlands side in metres: 96 (default), 192, 384; 768, 1536, 3072 for region baking only.
    #[serde(skip_serializing_if = "crate::Relief::is_default_side")]
    pub side: u16,
    /// Extra houses per ward (0..4), or Highlands street plots (0..12).
    #[schemars(range(max = 12))]
    pub homes: u8,
    /// 0..28, or 0..240 in towns and highlands (per 384 m square for large bakes).
    #[schemars(range(max = 240))]
    pub trees: u8,
    /// High crowns in the Highlands or a stand along the north edge of town.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub forest: bool,
    /// Reserve the first N town tree slots for the verges of the streets.
    #[schemars(range(max = 64))]
    #[serde(skip_serializing_if = "none")]
    pub roadside: u8,
    /// 0..10, or 0..64 in towns and highlands (per 384 m square for large bakes).
    #[schemars(range(max = 64))]
    pub rocks: u8,
    #[serde(skip_serializing_if = "Siting::is_pass")]
    pub siting: Siting,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hydrology: Option<crate::Hydrology>,
    /// Move one plot across a native deck where both banks can carry it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crossing: Option<RecipeBridge>,
    /// Build the fall between two riverside parcels as a walled terrace
    /// with a flight of steps, where it is high enough for the wall's kit
    /// and the ground takes both. The cart road goes round it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terrace: Option<RecipeTerrace>,
    /// Highlands curtains, laid in order as wall commands watch, watch2, ...
    /// Coordinates follow the street: +Z towards the river, +X across it.
    /// A straight line's single gate is flanked by a tower each side. A line
    /// the plots or the ground refuse is shortened, or left out.
    #[serde(skip_serializing_if = "Few::is_empty", deserialize_with = "walls")]
    #[schemars(with = "Vec<RecipeWall>", length(max = 4))]
    pub walls: Few<RecipeWall, 4>,
    /// How many generated buildings (0..4) grow a joined wing, where the
    /// kit gives their kind wings and a side of the plot has room.
    #[schemars(range(max = 4))]
    #[serde(skip_serializing_if = "none")]
    pub wings: u8,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeBridge {
    pub plot: u8,
    /// A kit from assets/crossings.json that crosses water. When absent, the
    /// highest ranked one that fits the river and its banks.
    #[serde(
        default,
        deserialize_with = "crossing_kit",
        skip_serializing_if = "Option::is_none"
    )]
    pub kit: Option<DeckName>,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeTerrace {
    /// A retaining kit from assets/terraces.json.
    #[schemars(with = "String")]
    pub wall: crate::terrain::Masonry,
    /// A crossing kit with steps from assets/crossings.json.
    #[serde(deserialize_with = "stair_kit")]
    pub stairs: DeckName,
}

// Names borrow the baked-in kit catalogue, never the input string.
type DeckName = &'static str;

fn crossing_kit<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<DeckName>, D::Error> {
    crate::DeckPlan::span(&String::deserialize(d)?)
        .map(|(name, _)| Some(name))
        .map_err(serde::de::Error::custom)
}

fn stair_kit<'de, D: serde::Deserializer<'de>>(d: D) -> Result<DeckName, D::Error> {
    crate::DeckPlan::steps(&String::deserialize(d)?)
        .map(|(name, _)| name)
        .map_err(serde::de::Error::custom)
}

/// One wall command: end, tower, end, with gates at the openings.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeWall {
    /// A kit from assets/barriers.json; stone when absent.
    #[serde(default, skip_serializing_if = "KitName::is_default")]
    #[schemars(with = "Option<String>")]
    pub kit: KitName,
    /// The tower's top; the kit's when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top: Option<crate::barrier::Top>,
    pub points: [[i32; 2]; 3],
    #[serde(
        default,
        skip_serializing_if = "Few::is_empty",
        deserialize_with = "openings"
    )]
    #[schemars(with = "Vec<[i32; 2]>", length(max = 4))]
    pub openings: Few<[i32; 2], 4>,
}

impl RecipeWall {
    // The ground the line's pieces cover and the margin a rigid plot keeps
    // from ungraded ground, in whole metres; none for a line that cannot lay.
    fn footprint(&self, place: impl Fn([i32; 2]) -> IVec2) -> Option<[IVec2; 2]> {
        let at = |p: [i32; 2]| place(p).to_array();
        let openings: Vec<_> = self.openings.iter().copied().map(at).collect();
        let pieces = crate::wall::lay(self.kit.name(), None, "_", &self.points.map(at), &openings);
        let (mut min, mut max) = (DVec2::INFINITY, DVec2::NEG_INFINITY);
        for (_, site) in pieces.ok()? {
            min = min.min(site.center - site.size * 0.5);
            max = max.max(site.center + site.size * 0.5);
        }
        Some([(min - 2.).floor().as_ivec2(), (max + 2.).ceil().as_ivec2()])
    }

    // The line, then the line a metre shorter at its far end at a time,
    // then at its near end, down to the shortest arms a wall can lay.
    fn shortened(self) -> impl Iterator<Item = Self> {
        let tower = IVec2::from(self.points[1]);
        let pull = move |mut wall: Self, end: usize| {
            let p = IVec2::from(wall.points[end]);
            ((p - tower).abs().max_element() > 4).then(|| {
                wall.points[end] = (p - (p - tower).signum()).to_array();
                wall
            })
        };
        let far = std::iter::successors(Some(self), move |w| pull(*w, 2));
        let near = std::iter::successors(pull(self, 0), move |w| pull(*w, 0));
        far.chain(near)
    }

    fn fits(&self, side: u16, place: impl Fn([i32; 2]) -> [i32; 2]) -> bool {
        // A tower or opening reaches half its plot past its point.
        let kit = self.kit.kit();
        let reach = kit.tower.size.max(kit.opening.width) * 0.5;
        self.points
            .iter()
            .chain(self.openings.iter())
            .copied()
            .flat_map(place)
            .all(|v| f64::from(v).abs() + reach <= f64::from(side) / 2.)
    }
}

/// A short list that keeps a recipe `Copy`. Reads and writes a JSON array.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Few<T, const N: usize> {
    len: u8,
    items: [T; N],
}

impl<T: Copy + Default, const N: usize> Default for Few<T, N> {
    fn default() -> Self {
        Self {
            len: 0,
            items: [T::default(); N],
        }
    }
}

impl<T, const N: usize> Few<T, N> {
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl<T, const N: usize> std::ops::Deref for Few<T, N> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.items[..usize::from(self.len)]
    }
}

impl<T: Copy + Default, const N: usize> TryFrom<&[T]> for Few<T, N> {
    type Error = String;
    fn try_from(items: &[T]) -> Result<Self, String> {
        let mut few = Self::default();
        if items.len() > N {
            return Err(format!("at most {N} entries"));
        }
        few.items[..items.len()].copy_from_slice(items);
        few.len = items.len() as u8;
        Ok(few)
    }
}

impl<T: Serialize, const N: usize> Serialize for Few<T, N> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        (**self).serialize(s)
    }
}

impl<T: Copy + Default, const N: usize> Few<T, N> {
    // Stop at the first entry past N and say what the list holds.
    pub(crate) fn read<'de, D: serde::Deserializer<'de>>(
        d: D,
        limit: &'static str,
    ) -> Result<Self, D::Error>
    where
        T: Deserialize<'de>,
    {
        struct Visit<T, const N: usize>(&'static str, std::marker::PhantomData<T>);
        impl<'de, T: Copy + Default + Deserialize<'de>, const N: usize> serde::de::Visitor<'de>
            for Visit<T, N>
        {
            type Value = Few<T, N>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                write!(f, "a list of at most {N} entries")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let mut few = Few::default();
                while let Some(item) = seq.next_element()? {
                    if usize::from(few.len) == N {
                        return Err(serde::de::Error::custom(self.0));
                    }
                    few.items[usize::from(few.len)] = item;
                    few.len += 1;
                }
                Ok(few)
            }
        }
        d.deserialize_seq(Visit::<T, N>(limit, std::marker::PhantomData))
    }
}

fn walls<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Few<RecipeWall, 4>, D::Error> {
    Few::read(d, "a recipe lays at most 4 walls")
}

fn openings<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Few<[i32; 2], 4>, D::Error> {
    Few::read(d, "a recipe wall has at most 4 openings")
}

fn none(count: &u8) -> bool {
    *count == 0
}

impl Default for Recipe {
    fn default() -> Self {
        Self {
            seed: 1,
            landscape: Landscape::Hillside,
            side: crate::Relief::default_side(),
            homes: 2,
            trees: 16,
            forest: false,
            roadside: 0,
            rocks: 6,
            siting: Siting::Pass,
            hydrology: None,
            crossing: None,
            terrace: None,
            walls: Few::default(),
            wings: 0,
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

    /// The stream of whatever has this id.
    pub(crate) fn named(seed: u32, id: &str) -> Self {
        let slot = (id.bytes()).fold(0x811c_9dc5_u32, |h, b| {
            (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
        });
        Self::new(seed, slot)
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

    pub(crate) fn scenery(&mut self, rock: bool, high_crown: bool) -> Site {
        let (prop, width) = if rock {
            (Prop::Boulder, 1.75 + self.offset(3))
        } else if high_crown {
            let prop = if self.pick(3) == 0 {
                Prop::Fir
            } else {
                Prop::Oak
            };
            (prop, 3.75 + self.offset(2))
        } else if self.pick(3) == 0 {
            (Prop::Fir, 2.25 + self.offset(2))
        } else {
            (Prop::Oak, 3. + self.offset(3))
        };
        let mut site = Site::new([0.; 2], [width; 2], None);
        site.prop = Some(prop);
        site.high_crown = !rock && high_crown;
        site.asset_seed = Some(self.next());
        site
    }

    fn offset(&mut self, quarters: u32) -> f64 {
        (f64::from(self.pick(quarters * 2 + 1)) - f64::from(quarters)) * 0.25
    }
}

impl Site {
    pub(crate) fn on_slope(
        &mut self,
        prop: Prop,
        grid: &crate::terrain::Lattice,
        height: impl Fn(glam::DVec2) -> f64,
    ) -> bool {
        if prop == Prop::Boulder {
            return true;
        }
        let h = height(self.center);
        // Keep crowns off cliff faces. Firs take the higher ground.
        if [glam::DVec2::X, glam::DVec2::Y]
            .into_iter()
            .any(|d| (height(self.center + d) - height(self.center - d)).abs() > 1.4)
        {
            return false;
        }
        // Avoid growing a second storey of trunk during generation.
        // Terrain edits keep an authored planting and refit its head.
        if grid.crown_rise(self, h as f32) > 3. {
            return false;
        }
        if h > 6. {
            self.prop = Some(Prop::Fir);
        } else {
            self.prop = Some(prop);
        }
        true
    }

    /// Reroll the superstructure without changing the existing parcel,
    /// entrance, hinge or connection settings.
    pub(crate) fn vary_building(&mut self, seed: u32) -> Result<(), String> {
        if self.door.is_none() {
            return Err("vary requires a building or outdoor prop".into());
        }
        if self.open_roof() {
            return Err("cannot reroll an open hall".into());
        }
        if let Some(c) = self.construction {
            let kit = crate::kit::kit()?;
            if self.loading_bay() {
                kit.loading_store(self, seed);
            } else {
                kit.roll(self, c.archetype, seed);
            }
            return Ok(());
        }
        // Keep the original stream and ranges for recipes and plans without a kit.
        let mut roll = Stream::new(seed, 0);
        self.asset_seed = Some(seed);
        let base = match self.landmark {
            Some(Landmark::Sails) => 38,
            Some(_) => 32,
            None => 27,
        };
        self.wall_height = Some((base + 2 * roll.pick(7)) as f32 / 10.);
        self.roof_rise = Some((12 + 2 * roll.pick(10)) as f32 / 10.);
        Ok(())
    }
}

// Local +X is the mill door normal; +Z is the wheel end. Keep the
// plots, walls and their street in this frame, including on the dry pass.
#[derive(Clone, Copy)]
struct Street {
    center: IVec2,
    right: IVec2,
    doors: [Side; 2],
    extension: i32,
}

impl crate::Bench {
    // The pinned street is part of the bake, even when closed. Its endpoints
    // determine the same grade without regenerating the river on a live edit.
    fn along([a, b]: [IVec2; 2]) -> Self {
        // Longer streets leave room behind both rows for joined wings.
        let half_width = if (a - b).abs().max_element() > 2 * Street::YARD {
            12
        } else {
            10
        };
        let margin = if a.x == b.x {
            IVec2::new(half_width, 1)
        } else {
            IVec2::new(1, half_width)
        };
        Self {
            min: (a.min(b) - margin).to_array(),
            max: (a.max(b) + margin).to_array(),
            landing: None,
            incline: None,
        }
    }
}

impl Street {
    // From the gate line to either end of the original four-plot yard.
    const YARD: i32 = 10;
    /// Farthest a parcel over the river starts from the street's own yard.
    const ACROSS: i32 = 26;

    // Grow inland in pairs, never towards the water. Both resident and
    // streamed grades use this length.
    fn extension(plots: u8) -> i32 {
        i32::from(plots.saturating_sub(4).div_ceil(2)) * 8
    }

    fn at(self, x: i32, z: i32) -> IVec2 {
        self.center + self.right * x + self.right.perp() * z
    }

    fn ends(self) -> [IVec2; 2] {
        [-Self::YARD - self.extension, Self::YARD].map(|z| self.at(0, z))
    }

    fn bench(self) -> crate::Bench {
        crate::Bench::along(self.ends())
    }

    // Continue the street along the clear edge of the yard opposite the
    // wheel. Work in the same frame as the plots and look across the
    // solved channel for a second, dry parcel.
    fn crossing(
        self,
        session: &mut Session,
        kit: DeckName,
        base: crate::Bench,
    ) -> Result<Option<IVec2>, String> {
        let near = Self::YARD;
        let far = near + Self::ACROSS;
        let field = session.world.relief.as_ref().unwrap();
        for far in [far, far - 4, far - 8, far - 12] {
            for offset in (0..Self::YARD).rev() {
                let a = self.at(offset, near);
                let b = self.at(offset, far + 8);
                let across = self.right.perp();
                let pad = self.right.abs();
                let mut bench = base;
                let left = self.at(offset - 14, far);
                let right = b + self.right * 3 + across * 6;
                let landing = [left.min(right).to_array(), left.max(right).to_array()];
                bench.landing = Some(landing);
                if !bench.fits(field.plan) {
                    continue;
                }
                let pad_h = base.incline.map_or(0., |r| r.heights[0]);
                if base.incline.is_some()
                    && !parcels::Survey::fits(field, crate::Bench::rect(landing), pad_h)
                {
                    continue;
                }
                let reach = session
                    .world
                    .calm_reach((a.min(b) - pad).to_array(), (a.max(b) + pad).to_array())?;
                if reach.wet_samples == 0 || reach.first_over_limit.is_some() {
                    continue;
                }
                let mut grade = field.clone();
                if grade.grade(bench).is_err() {
                    continue;
                }
                let mut points = vec![self.at(0, near), a, b];
                points.dedup();
                let mut candidate = Session {
                    world: World {
                        relief: Some(grade),
                        ..session.world.clone()
                    },
                    ..Default::default()
                };
                if candidate
                    .execute(Command::Road {
                        id: BRIDGE.into(),
                        level: Some("native".into()),
                        points: points
                            .into_iter()
                            .map(|p| p.as_dvec2().to_array())
                            .collect(),
                        deck: Some(crate::DeckPlan {
                            kit: kit.to_owned(),
                        }),
                        earthwork: None,
                    })
                    .is_err()
                {
                    continue;
                }
                session.world = candidate.world;
                return Ok(Some(self.at(offset - 5, far + 6)));
            }
        }
        Ok(None)
    }
}

impl Recipe {
    pub(crate) fn bake_only(side: u16) -> bool {
        matches!(side, 768 | 1536 | 3072)
    }

    pub(crate) fn validate(self) -> Result<(), String> {
        if self.forest && !matches!(self.landscape, Landscape::Town | Landscape::Highlands) {
            return Err("forest requires town or highlands".into());
        }
        if self.roadside > self.trees.min(64)
            || (self.roadside > 0 && self.landscape != Landscape::Town)
        {
            return Err("roadside uses up to 64 of the town's tree slots".into());
        }
        if self.hydrology.is_some() && self.landscape != Landscape::Highlands {
            return Err("hydrology requires highlands".into());
        }
        // A bake-only side fits its plots to land prepared region by region,
        // after the pass; no resident world tries their wings.
        if self.wings > 0 && Self::bake_only(self.side) {
            return Err("wings need a map side of at most 384 m".into());
        }
        if !self.walls.is_empty()
            && (self.landscape != Landscape::Highlands
                || Self::bake_only(self.side)
                || self.walls.iter().any(|w| !w.fits(self.side, |p| p)))
        {
            return Err("wall must fit inside a 96, 192 or 384 m Highlands map".into());
        }
        if let Some(bridge) = self.crossing
            && (self.siting != Siting::Riverside || !(1..=self.homes).contains(&bridge.plot))
        {
            return Err("a crossing needs a riverside plot".into());
        }
        if self.terrace.is_some() && self.siting != Siting::Riverside {
            return Err("a terrace needs a riverside street".into());
        }
        if self.siting == Siting::Riverside
            && (self.hydrology.is_none() || self.homes < 2 || Self::bake_only(self.side))
        {
            return Err(
                "riverside needs hydrology and at least two plots on resident relief".into(),
            );
        }
        if self.landscape != Landscape::Highlands && self.side != crate::Relief::default_side() {
            return Err("only highlands support changing terrain side".into());
        }
        let (trees, rocks) = self.landscape.scenery_limits();
        let plots = self.landscape.plot_limit();
        if self.homes > plots || self.wings > 4 || self.trees > trees || self.rocks > rocks {
            return Err(format!(
                "recipe supports 0..{plots} homes, 0..4 wings, 0..{trees} trees and 0..{rocks} rocks"
            ));
        }
        Ok(())
    }

    pub(crate) fn build(self) -> Result<World, String> {
        self.validate()?;
        let mut session = Session::default();
        match self.landscape {
            Landscape::Town => self.town(&mut session)?,
            Landscape::Highlands => {
                if Self::bake_only(self.side) {
                    return Err("large highlands require --bake-regions; open the resulting .sqlite package".into());
                }
                session
                    .world
                    .set_terrain(self.highland_relief(), self.hydrology)?;
                self.pass(&mut session)?;
            }
            _ => self.village(&mut session)?,
        }
        self.grow_wings(&mut session.world)?;
        self.scatter(&mut session.world)?;
        if self.landscape == Landscape::Highlands {
            let cover = Cover::generated(self, &session.world);
            session.world.cover = Some(Box::new(cover));
        }
        Ok(session.world)
    }

    pub(crate) fn highland_relief(self) -> crate::Relief {
        crate::Relief {
            seed: self.seed,
            side: self.side,
            peak: 14.,
            half_pass: 10,
            age: 0.,
        }
    }

    pub(crate) fn baked_bench(self, pass: &[DVec2], relief: crate::Relief) -> Option<crate::Bench> {
        // A river without a suitable bench has the original through road.
        let [a, b] = pass else { return None };
        let extent = (*a - *b).abs();
        if self.siting != Siting::Riverside
            || a.round() != *a
            || b.round() != *b
            || extent.min_element() != 0.
            || extent.max_element() != f64::from(2 * Street::YARD + Street::extension(self.homes))
        {
            return None;
        }
        let bench = crate::Bench::along([a.as_ivec2(), b.as_ivec2()]);
        bench.fits(relief).then_some(bench)
    }

    pub(crate) fn pass(self, session: &mut Session) -> Result<(), String> {
        let half = f64::from(self.side) / 2.;
        let mut layout = None;
        let mut landing = None;
        if self.siting == Siting::Riverside {
            let field = session.world.relief.as_ref().unwrap();
            let candidates: Vec<_> = (parcels::Layout::survey(&session.world, &self).into_iter())
                .take(16)
                .map(|c| c.terraced(&session.world, &self).walled(field, &self))
                .collect();
            layout = candidates.first().copied();
            if let Some(bridge) = self.crossing {
                // A failed crossing need not strand an otherwise good
                // valley. Bound the number of expensive terrain regrades.
                let kits = match bridge.kit {
                    Some(kit) => vec![kit],
                    None => crate::DeckPlan::over_water(true),
                };
                'sited: for candidate in candidates {
                    for &kit in &kits {
                        if let Some(p) = candidate.bank.crossing(session, kit, candidate.bench)? {
                            layout = Some(candidate);
                            landing = Some((bridge.plot, p));
                            break 'sited;
                        }
                    }
                }
            }
        }
        let (street, points) = if let Some(plan) = layout {
            if landing.is_none() {
                session.world.relief.as_mut().unwrap().grade(plan.bench)?;
            }
            let ends = if plan.bench.incline.is_some() {
                for road in plan.approach(&self) {
                    session.execute(road)?;
                }
                [plan.gate.ends()[0], plan.gate.at(0, 4)]
            } else {
                plan.gate.ends()
            };
            (plan.gate, ends.map(|p| p.as_dvec2().to_array()).to_vec())
        } else {
            // Dry recipes and rivers without a suitable bench keep the pass.
            (
                Street {
                    center: IVec2::ZERO,
                    right: IVec2::X,
                    doors: [Side::West, Side::East],
                    extension: Street::extension(self.homes),
                },
                vec![
                    [1., -half],
                    [-1., -29.],
                    [0., -13.],
                    [0., 13.],
                    [1., 30.],
                    [-1., half],
                ],
            )
        };
        session.execute(Command::Road {
            id: PASS.into(),
            level: None,
            points,
            earthwork: None,
            deck: None,
        })?;
        for i in 0..self.homes {
            let east = i % 2 == 0;
            let quay = layout.map_or(street, |plan| plan.bank);
            let street = if matches!(i, 1 | 2) { quay } else { street };
            // The loading yard takes the inland end of the approach.
            // Two workshops face one another at the water; houses fill
            // the two rows back from the gate.
            let z = match i {
                0 => -6 - street.extension,
                1 | 2 => 6,
                _ => -6 - Street::extension(i),
            };
            let (at, door) = match landing {
                Some((slot, p)) if slot == i + 1 => (p, quay.doors[1]),
                _ => (
                    street.at(if east { 5 } else { -5 }, z),
                    street.doors[usize::from(!east)],
                ),
            };
            let mut plot = Site::new(at.as_dvec2().to_array(), [5., 5.], Some(door));
            plot.door_angle = Some(90.);
            let seed = Stream::new(self.seed, u32::from(i) + 1).next();
            // Fit the default bread route's workshops at generation, not
            // when a player assigns a delivery to an existing building.
            match (self.hydrology, i) {
                (Some(_), 0) => {
                    plot.landmark = Some(Landmark::Lantern);
                    crate::kit::kit()?.loading_store(&mut plot, seed);
                }
                (Some(_), 1) => crate::kit::kit()?.roll(&mut plot, Archetype::Watermill, seed),
                (Some(_), 2) => crate::kit::kit()?.roll(&mut plot, Archetype::Bakery, seed),
                (Some(_), _) => crate::kit::kit()?.roll(&mut plot, Archetype::House, seed),
                _ => plot.vary_building(seed)?,
            }
            let id = format!("plot{}", i + 1);
            let world = &mut session.world;
            world.place(id.clone(), plot)?;
            // Placement cuts the race and seats the wheel. If neither
            // that race nor the river turns it, keep the same workshop
            // on this plot but remove the water drive and its earthwork.
            let built = &world.sites[&id];
            if built.stalled(|p| Some(world.water(p))) {
                let mut mill = built.plan.clone();
                crate::kit::kit()?.roll(&mut mill, Archetype::Mill, seed);
                world.place(id, mill)?;
            }
        }
        self.defences(&mut session.world, street);
        Ok(())
    }

    // Four connected market streets. Pin the through roads and leave
    // individual door approaches to the ordinary path solver. A ward owns
    // its plots, not a separate coordinate system or private road network.
    fn town(self, session: &mut Session) -> Result<(), String> {
        let mut layout = Stream::new(self.seed, 0);
        let streets = [-51., -17., 17., 51.].map(|z| z + layout.offset(10));
        for (row, z) in streets.into_iter().enumerate() {
            session.execute(Command::Road {
                id: format!("market-{}", row + 1),
                level: None,
                points: vec![[-79., z], [79., z]],
                earthwork: None,
                deck: None,
            })?;
        }
        // Keep cross streets in reserved gaps. Each intersects every
        // market, so a change of destination can cross ward boundaries.
        for (i, x) in [-40., 0., 40.].into_iter().enumerate() {
            session.execute(Command::Road {
                id: format!("link-{}", i + 1),
                level: None,
                points: streets.map(|z| [x + layout.offset(4), z]).to_vec(),
                earthwork: None,
                deck: None,
            })?;
        }
        for ward in 0..16_u32 {
            let street = streets[(ward / 4) as usize];
            let center = -60. + 40. * f64::from(ward % 4);
            for slot in 0..self.homes + 3 {
                let mut plot = Stream::new(self.seed, 1000 + ward * 8 + u32::from(slot));
                let (mut id, kit, top, index, count) = self.plot(slot);
                if ward > 0 {
                    id.push_str(&format!("-{}", ward + 1));
                }
                let span = match count {
                    1 => 0.,
                    2 => 20.,
                    3 => 23.,
                    _ => 25.5,
                };
                let step = span / f64::from((count - 1).max(1));
                let x = center - span * 0.5 + step * f64::from(index) + plot.offset(2);
                let width = if kit.is_some() { 5.75 } else { 4.75 };
                let size = [width + plot.offset(2), 5.25 + plot.offset(3)];
                let gap = size[1] * 0.5 + 3.75 + plot.offset(4);
                let (z, side) = if top {
                    (street - gap, Side::South)
                } else {
                    (street + gap, Side::North)
                };
                let mut site = Site::new([x, z], size, Some(side));
                site.door_angle = Some(90.);
                site.landmark = kit;
                self.roll_plot(&mut site, slot, plot.next())?;
                session.world.place(id, site)?;
            }
        }
        Ok(())
    }

    /// Give `wings` of the generated buildings a joined wing, in a seeded
    /// order of buildings, sides and kit sizes. A wing grows the parcel on
    /// its side, so the body, and with it the door, stays where it was.
    /// The world's own placement rules decide whether that side has room;
    /// a building without room on any side keeps its plot.
    fn grow_wings(self, world: &mut World) -> Result<(), String> {
        if self.wings == 0 {
            return Ok(());
        }
        let kit = crate::kit::kit()?;
        let mut order = Stream::new(self.seed, WINGS);
        let mut ids: Vec<_> = (world.sites.iter())
            .filter(|(_, s)| {
                s.construction
                    .is_some_and(|c| !kit.wings(c.archetype).is_empty())
            })
            .map(|(id, _)| id.clone())
            .collect();
        // Only a highlands map can be baked into streamed regions.
        let longest = if self.landscape == Landscape::Highlands {
            crate::MAX_BAKED_PARCEL
        } else {
            f64::INFINITY
        };
        let mut grown = 0;
        while grown < self.wings && !ids.is_empty() {
            let id = ids.remove(order.pick(ids.len() as u32) as usize);
            let plot = world.sites[&id].plan.clone();
            let mut roll = Stream::new(order.next(), 0);
            if (kit.grown(&plot, longest, &mut roll).into_iter())
                .any(|winged| world.place(id.clone(), winged).is_ok())
            {
                grown += 1;
            }
        }
        Ok(())
    }

    fn plot(self, slot: u8) -> (String, Option<Landmark>, bool, u8, u8) {
        let upper = 2 + self.homes / 2;
        let lower = 1 + self.homes.div_ceil(2);
        let (id, kit, top, index) = match slot {
            0 => ("bakery".into(), Some(Landmark::TwinStacks), false, 0),
            1 => ("mill".into(), Some(Landmark::Sails), true, upper - 1),
            2 => ("store".into(), Some(Landmark::Lantern), true, 0),
            n => (format!("home{}", n - 2), None, n % 2 == 0, (n - 1) / 2),
        };
        (id, kit, top, index, if top { upper } else { lower })
    }

    fn roll_plot(self, site: &mut Site, slot: u8, seed: u32) -> Result<(), String> {
        if matches!(self.landscape, Landscape::Street | Landscape::Town) {
            // Removing sails or lantern later doesn't change the slot's rolls.
            let archetype = match slot {
                1 => Archetype::Mill,
                2 => Archetype::Store,
                _ => Archetype::House,
            };
            let kit = crate::kit::kit()?;
            kit.roll(site, archetype, seed);
            if self.landscape == Landscape::Town {
                let c = site.construction.as_mut().unwrap();
                c.eave_lip = Some(kit.town_eave_lip);
                c.crown_clearance = crate::CrownClearance::Model;
            }
            Ok(())
        } else {
            site.vary_building(seed)
        }
    }

    fn village(self, session: &mut Session) -> Result<(), String> {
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
        for slot in 0..3 + self.homes {
            let mut plot = Stream::new(self.seed, u32::from(slot) + 1);
            let (id, kit, top, index, count) = self.plot(slot);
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
            self.roll_plot(&mut site, slot, plot.next())?;
            session.world.place(id, site)?;
        }

        // Give each level a short main street. The two hillside streets
        // meet the ends of the flight; smaller branches grow automatically.
        let radius = 5.5 + f64::from(self.homes) + land.offset(3);
        let mut street = |name: &str, z: f64| {
            session
                .execute(Command::Road {
                    id: name.into(),
                    level: None,
                    points: vec![[-radius, z], [radius, z]],
                    earthwork: None,
                    deck: None,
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
        Ok(())
    }

    fn scatter(self, world: &mut World) -> Result<(), String> {
        match self.scatter_where(world, |_| true).first() {
            Some(id) => Err(format!("no clear plot for {id}")),
            None => Ok(()),
        }
    }

    /// Place the chosen slots through the same checks as an authored site.
    /// Returns the slots that found no room within the attempt budget.
    fn scatter_where(self, world: &mut World, slot: impl Fn(&str) -> bool) -> Vec<String> {
        let mut unplaced = Vec::new();
        // Protect the initial lane, stair approaches and footpaths. Later
        // manual edits use normal routing around the placed objects.
        let snapshot = world.snapshot();
        let lanes: Vec<_> = snapshot
            .generated_roads
            .iter()
            .chain(snapshot.paths.values().flatten())
            .cloned()
            .collect();
        let (extent_x, extent_z, rock_seed) = match self.landscape {
            Landscape::Town => (336, 266, 400),
            Landscape::Highlands => {
                let edge = u32::from(self.side) * 2 - 6;
                (edge, edge, 400)
            }
            _ => (75, 56, 200),
        };
        // In roomy wet forests keep a 16 m clearing around the spillway
        // and group the scatter into stands. This reserves open banks
        // for settlement. Every slot keeps its own stream, so a later land
        // or water edit moves only the slots it displaces.
        let wet_forest = self.hydrology.filter(|_| self.forest && self.side >= 192);
        for (prefix, count, first) in [("tree", self.trees, 100), ("rock", self.rocks, rock_seed)] {
            for i in 0..count {
                let id = format!("{prefix}{}", i + 1);
                if !slot(&id) {
                    continue;
                }
                let mut roll = Stream::new(self.seed, first + u32::from(i));
                let roadside = prefix == "tree" && i < self.roadside;
                let mut site = roll.scenery(prefix == "rock", self.forest || roadside);
                let prop = site.prop.unwrap();
                let market = roadside.then(|| world.roads[&format!("market-{}", i % 4 + 1)][0].y);
                let link = roadside.then(|| &world.roads[&format!("link-{}", i % 3 + 1)]);
                // Bounded rejection, expanding into the outskirts on dense maps.
                let mut placed = None;
                let found = (0..256).any(|attempt| {
                    #[cfg(test)]
                    ATTEMPTS.set(ATTEMPTS.get() + 1);
                    let extra = (attempt / 16) * 4;
                    site.center = if let (Some(street), Some(link)) = (market, link) {
                        let sign = if roll.pick(2) == 0 { -1. } else { 1. };
                        // Try the cross streets too; a crowded frontage
                        // never forces a narrower doorway sight line.
                        if i >= 4 && attempt >= 5 && roll.pick(2) == 0 {
                            let j = roll.pick(3) as usize;
                            let p = link[j].lerp(link[j + 1], f64::from(roll.pick(128)) / 128.);
                            [p.x + sign * 1.5, p.y]
                        } else {
                            [roll.offset(312), street + sign * 1.5]
                        }
                    } else if wet_forest.is_some() {
                        const STANDS: u32 = 12;
                        let stand = u32::from(i) % STANDS;
                        if let Some(b) = world.relief.as_ref().and_then(|f| f.bench)
                            && stand < 2
                            && attempt < 32
                        {
                            // Two stands follow the long edges of a clearing;
                            // the same slope, water and setback checks apply.
                            let b = b
                                .incline
                                .map_or(b, |r| crate::Bench::rect(r.inland))
                                .bounds();
                            let mut p = (b.min + b.max) * 0.5;
                            let across = usize::from(b.max.x - b.min.x > b.max.y - b.min.y);
                            p[across] = if stand == 0 {
                                b.min[across] - 6.
                            } else {
                                b.max[across] + 6.
                            };
                            p[across] += roll.offset(16);
                            p[1 - across] += roll.offset(96);
                            p.to_array()
                        } else {
                            let mut grove = Stream::new(self.seed, 600 + stand);
                            let range = extent_x - 64;
                            [
                                grove.offset(range) + roll.offset(64 + extra),
                                grove.offset(range) + roll.offset(64 + extra),
                            ]
                        }
                    } else if self.landscape == Landscape::Town && site.high_crown {
                        // Taper the edges of the stand; expand away from
                        // the houses as the middle fills up.
                        [
                            roll.offset(120 + extra) + roll.offset(40),
                            -73. - f64::from(extra) * 0.25
                                + roll.offset(44 + extra)
                                + roll.offset(20),
                        ]
                    } else {
                        [roll.offset(extent_x + extra), roll.offset(extent_z + extra)]
                    }
                    .into();
                    if let Some(h) = wet_forest
                        && site
                            .center
                            .distance(glam::IVec2::from(h.spillway.at).as_dvec2())
                            < 16. + site.size.max_element() * 0.5
                    {
                        return false;
                    }
                    if let Some(field) = &world.relief
                        && (field.bench.is_some_and(|b| {
                            b.parcels()
                                .any(|p| site.setback().overlaps(p.bounds().expanded(3.)))
                        }) || !site.on_slope(prop, &field.grid, |p| field.height(p)))
                    {
                        return false;
                    }
                    // Keep the planted verge out of a seven-metre-wide
                    // sight line along each approach, including its door.
                    let clearance = if roadside {
                        3.5
                    } else {
                        crate::routes::ROAD_RADIUS
                    };
                    if lanes.iter().any(|lane| site.obstructs(lane, clearance)) {
                        return false;
                    }
                    // One rule for whether anything may stand here.
                    placed = world.prepare_site(&id, site.clone()).ok();
                    placed.is_some()
                });
                match placed {
                    Some(placed) if found => {
                        world.sites.insert(id, placed);
                    }
                    _ => unplaced.push(id),
                }
            }
        }
        unplaced
    }
}

#[cfg(test)]
thread_local! { static ATTEMPTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
mod forest;
