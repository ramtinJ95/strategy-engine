//! One original cast, visited one CPU page at a time by the storage owner.
//! No window, renderer, or reference into an evictable presentation page.
use super::{
    Key, SIDE, check_point,
    navigation::Laid,
    owner, start,
    storage::{Header, Result, Store},
};
use crate::{
    Hit, PlacedSite, Support, Water,
    geometry::{Cast, contact_order},
    sight::Tile,
    state::{Saved, state},
    terrain::Lattice,
};
use glam::{DVec2, DVec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::Arc;

mod crossing;
pub use crossing::{CrossingStream, import_crossing};
mod forecast;
mod ground;
pub use forecast::Forecast;
#[cfg(feature = "luau-dispatch")]
pub(crate) use forecast::live::Valley;
pub(super) use forecast::live::{
    Answer, Broken, Closure, FollowUp, Followed, Heard, RoadChange, SiteChange, Stood, Town, Undo,
    Update, follow_up, hear, prepare, stand,
};
#[cfg(feature = "viewer")]
pub(super) use forecast::live::{DraftSite, draft_sites};
pub(super) use forecast::{Folk, Request, Walks, probe_props, settle_in};
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Probe {
    Sample {
        at: [f64; 2],
    },
    Sweep {
        from: [f64; 3],
        to: [f64; 3],
        size: [f64; 3],
    },
}

#[derive(Debug, Serialize)]
pub struct Impact {
    pub time: f64,
    pub owner: Key,
    pub hit: Hit,
    #[serde(skip)]
    tile_rank: [i32; 2],
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reading {
    Sample {
        elevation: f64,
        level: &'static str,
        part: Option<crate::Part>,
        water: Water,
    },
    /// First contact per obstacle, in resident precedence order.
    Sweep { impacts: Vec<Impact> },
}

// One 64x64 bitset covers the largest supported map. Two pages of at
// most 1 MiB each, evict before decoding. Reserve 512 KiB for decode
// scratch (57² samples x 24 bytes, one plan/model and vector growth).
const ENTRIES: usize = 2;
/// The pages held while an edit finds the ways of crews anew: a way round
/// goes over a dozen of them, and is read there and back, and by each crew.
const WAY: usize = 16;
const PAGE_BYTES: usize = 1 << 20;
const DECODE: usize = 512 << 10;
const MAX_PAGES: u32 = 512;
const MAX_HITS: usize = 4096;
const WORK_BYTES: usize = 2 << 20;

struct Page {
    revision: i64,
    key: Key,
    grid: Lattice,
    sites: Vec<(String, PlacedSite)>,
    bytes: usize,
}

impl Page {
    fn load(store: &Store, side: i32, revision: i64, key: Key) -> Result<Self> {
        let n = store.physical_count(key)?;
        let grid = store.grid(key)?;
        let mut sites = Vec::with_capacity(n);
        let mut bytes =
            size_of::<Self>() + grid.heap_bytes() + n * size_of::<(String, PlacedSite)>();
        store.visit_sites(key, |id, plan| {
            let y = grid.map_height(side, plan.center) as f32;
            let site = store.assemble(&id, plan, y, &grid)?;
            bytes += id.capacity() + site.model.retained_bytes();
            if bytes > PAGE_BYTES {
                return Err("physical region exceeds 1 MiB".into());
            }
            sites.push((id, site));
            Ok(())
        })?;
        Ok(Self {
            revision,
            key,
            grid,
            sites,
            bytes,
        })
    }
}

enum Question {
    Sample(DVec2),
    Sweep(Cast, Vec<Impact>),
}

// The same 64×64 mask covers one cast or every owner read while
// preparing a walk, including cold overhangs and removed props.
#[derive(Clone, Debug)]
pub(super) struct Owners([u64; 64]);

impl Owners {
    fn mark(&mut self, [x, z]: Key) {
        self.0[z as usize] |= 1u64 << x;
    }

    pub fn contains(&self, [x, z]: Key) -> bool {
        self.0[z as usize] & (1u64 << x) != 0
    }
}

#[derive(Clone, Debug)]
pub(super) struct Prepared {
    pub trial: crate::Trial,
    pub owners: std::sync::Arc<Owners>,
    /// Everyone here with the work this trial gave them, until the session
    /// that began it takes them over.
    pub hired: Option<Box<crate::people::People>>,
    /// The next edit is nobody's choice: a crew that it leaves no way stops
    /// until there is one again, and does not hold the edit up.
    pub must: bool,
}

state!(Prepared { kept: trial, owners; passing: hired, must; });

impl Saved for Owners {
    fn write(&self) -> std::result::Result<Value, String> {
        self.0.to_vec().write()
    }
    fn read(from: Value) -> std::result::Result<Self, String> {
        let rows: Vec<u64> = Saved::read(from)?;
        Ok(Self(rows.try_into().map_err(|_| "is of other land")?))
    }
}

impl Saved for crate::Trial {
    fn write(&self) -> std::result::Result<Value, String> {
        match self {
            Self::Traffic(t) => t.write(),
            Self::Solo(_) => Err("is a solo walk".into()),
        }
    }
    fn read(from: Value) -> std::result::Result<Self, String> {
        Saved::read(from).map(Self::Traffic)
    }
}

struct Query {
    revision: i64,
    cells: Owners,
    question: Question,
}

impl Query {
    fn new(store: &Store, side: i32, revision: i64, probe: Probe) -> Result<Self> {
        match probe {
            Probe::Sample { at } => {
                let p = DVec2::from(at);
                check_point(side, p)?;
                let mut cells = Owners([0; 64]);
                cells.mark(owner(side, p));
                Ok(Self {
                    revision,
                    cells,
                    question: Question::Sample(p),
                })
            }
            Probe::Sweep { from, to, size } => {
                let cast = Cast::checked(from, to, size)?;
                for point in [from, to] {
                    check_point(side, DVec3::from(point).xz())?;
                }
                Self::cast(Some(&store.side_owners()?), side, revision, cast)
            }
        }
    }

    // Water uses the same footprint but needs no overhanging site owners.
    fn cast(sides: Option<&[[Key; 3]]>, side: i32, revision: i64, cast: Cast) -> Result<Self> {
        let mut cells = Owners([0; 64]);
        // A box meets each building square to its plot.
        let reach = sides.map_or(cast, |_| cast.any_way());
        let touches = |lo, hi| {
            let a = start(side, lo);
            let b = start(side, hi) + DVec2::splat(SIDE.into());
            reach.reaches([
                DVec3::new(a.x, f64::NEG_INFINITY, a.y),
                DVec3::new(b.x, f64::INFINITY, b.y),
            ])
        };
        for z in 0..side / SIDE {
            for x in 0..side / SIDE {
                if touches([x, z], [x, z]) {
                    cells.mark([x, z]);
                }
            }
        }
        // Reach into neighbouring owners, including just-touching
        // foliage and roof overhangs. Each owner is processed once.
        for &[key, lo, hi] in sides.unwrap_or_default() {
            if touches(lo, hi) {
                cells.mark(key)
            }
        }
        if cells.0.iter().map(|r| r.count_ones()).sum::<u32>() > MAX_PAGES {
            return Err("physical sweep exceeds region budget".into());
        }
        Ok(Self {
            revision,
            cells,
            question: Question::Sweep(cast, Vec::new()),
        })
    }

    fn next(&mut self) -> Option<Key> {
        let z = self.cells.0.iter().position(|&bits| bits != 0)?;
        let x = self.cells.0[z].trailing_zeros();
        self.cells.0[z] &= self.cells.0[z] - 1;
        Some([x as i32, z as i32])
    }

    const fn work_bytes(capacity: usize) -> usize {
        // Include both vectors during growth and the bounded site IDs.
        size_of::<Self>() + DECODE + capacity * (2 * size_of::<Impact>() + crate::MAX_ID_LEN)
    }

    fn visit(&mut self, side: i32, page: &Page, contacts: &mut usize) -> Result<Option<Reading>> {
        match &mut self.question {
            Question::Sample(p) => {
                let Support {
                    elevation,
                    part,
                    level,
                } = Support::relief(page.grid.map_height(side, *p));
                Ok(Some(Reading::Sample {
                    elevation,
                    part,
                    level,
                    water: page.grid.map_water(side, *p),
                }))
            }
            Question::Sweep(cast, hits) => {
                let mut overflow = false;
                cast.sweep_region(
                    &page.grid,
                    page.sites.iter().map(|(id, s)| (id, s)),
                    |time, hit, tile_rank| {
                        if hits.len() == MAX_HITS || *contacts == MAX_HITS {
                            overflow = true;
                        } else {
                            *contacts += 1;
                            if hits.len() == hits.capacity() {
                                // Explicit growth so even the last doubling stays in budget.
                                hits.reserve_exact(hits.len().max(4));
                            }
                            hits.push(Impact {
                                time,
                                owner: page.key,
                                tile_rank,
                                hit,
                            });
                        }
                    },
                );
                if overflow {
                    return Err("physical sweep exceeds contact budget".into());
                }
                if self.cells.0.iter().any(|&r| r != 0) {
                    return Ok(None);
                }
                hits.sort_unstable_by(|a, b| {
                    contact_order((a.time, &a.hit.site), (b.time, &b.hit.site))
                        .then_with(|| a.tile_rank.cmp(&b.tile_rank))
                });
                // All relief tiles are one obstacle in the resident world.
                let mut terrain = false;
                hits.retain(|i| {
                    i.hit.site != crate::basis::TERRAIN || !std::mem::replace(&mut terrain, true)
                });
                Ok(Some(Reading::Sweep {
                    impacts: std::mem::take(hits),
                }))
            }
        }
    }
}

const _: () = assert!(MAX_HITS.is_power_of_two() && Query::work_bytes(MAX_HITS) <= WORK_BYTES);

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Stats {
    pub loads: u64,
    #[cfg(test)]
    pub reads: u64,
    pub peak_pages: usize,
    pub peak_bytes: usize,
    pub peak_work: usize,
    pub forecast: forecast::Cost,
}

type Tiles = std::collections::BTreeMap<Key, Arc<Tile>>;

pub(super) struct Simulation {
    side: i32,
    pub revision: i64,
    pages: VecDeque<Page>,
    /// How many pages it may hold now.
    room: usize,
    active: Option<Query>,
    pub stats: Stats,
    /// The package's ground after its road beds were dug and its decks
    /// laid, rebuilt once from its header when first needed (None: neither).
    ground: Option<Option<Arc<crate::terrain::Field>>>,
    /// Where people can stand, as far as anyone has asked: for each width of
    /// body, the one last asked about last.
    tracts: Vec<ground::Tracts>,
    /// Where there is no way in the published layout, as far as a rule asked.
    closed: Option<forecast::Closed>,
    /// What stands on the ground of a layout and a save revision, for sight,
    /// as far as anyone has looked.
    tiles: Option<(Arc<super::Navigation>, i64, Tiles)>,
    /// How many searches for a way went through all the land they can reach.
    #[cfg(test)]
    floods: usize,
    /// What the published layout's regions paint.
    pub(super) laid: Arc<Laid>,
    /// While it only looks at what the player aims at: what waits for it
    /// meanwhile, and whether it gave way to that.
    pub(super) aim: Option<(super::worker::Waiting, bool)>,
}

impl Simulation {
    pub fn new(header: &Header) -> Result<Self> {
        let mut sim = Self {
            aim: None,
            side: header.recipe.side.into(),
            revision: header.revision,
            pages: VecDeque::with_capacity(ENTRIES),
            room: ENTRIES,
            active: None,
            stats: Stats::default(),
            ground: None,
            tracts: Vec::new(),
            closed: None,
            tiles: None,
            #[cfg(test)]
            floods: 0,
            laid: Arc::new(Laid {
                roads: header.roads.clone(),
                ..Laid::default()
            }),
        };
        if header.roads.iter().any(crate::Road::decked) {
            let (ground, legs) = super::storage::scene_ground_and_legs(
                header.recipe,
                &header.scene,
                Some(&header.races),
            )?;
            sim.laid = Laid::new(ground.clone(), &legs, header.roads.clone()).into();
            sim.ground = Some(Some(ground));
        } else if !header.races.is_empty() {
            let ground = header.ground_arc()?;
            sim.laid = Arc::new(Laid {
                ground: ground.clone(),
                roads: header.roads.clone(),
                ..Laid::default()
            });
            sim.ground = Some(ground);
        }
        Ok(sim)
    }

    /// An error once anything waits for an aim, which then leaves off.
    fn go_on(&mut self) -> std::result::Result<(), String> {
        let Some((waiting, gave_way)) = &mut self.aim else {
            return Ok(());
        };
        *gave_way |= waiting.load(std::sync::atomic::Ordering::Relaxed) > 0;
        (!*gave_way)
            .then_some(())
            .ok_or_else(|| super::GAVE_WAY.into())
    }

    pub(super) fn surface(&self) -> Option<&crate::terrain::Field> {
        self.laid.ground.as_deref()
    }

    pub fn busy(&self) -> bool {
        self.active.is_some()
    }

    pub fn start(&mut self, store: &Store, revision: i64, probe: Probe) -> Result<()> {
        self.active = Some(Query::new(store, self.side, revision, probe)?);
        Ok(())
    }

    /// Hold so many pages from now on, the last ones read.
    fn hold(&mut self, room: usize) {
        self.room = room;
        self.pages.drain(..self.pages.len().saturating_sub(room));
    }

    fn load_page(&mut self, store: &Store, key: Key) -> Result<Page> {
        // Count the incoming page while decoding, not just after publication.
        self.stats.peak_pages = self.stats.peak_pages.max(self.pages.len() + 1);
        Page::load(store, self.side, self.revision, key)
    }

    fn page(&mut self, store: &Store, key: Key, revision: i64) -> Result<&Page> {
        #[cfg(test)]
        {
            self.stats.reads += 1;
        }
        if revision != self.revision {
            return Err("stale physical read".into());
        }
        let i = self
            .pages
            .iter()
            .position(|p| p.key == key && p.revision == self.revision);
        let page = if let Some(i) = i {
            if self.room > ENTRIES
                && i + 1 < self.pages.len()
                && let Some(hit) = self.pages.remove(i)
            {
                self.pages.push_back(hit);
                self.pages.back().unwrap()
            } else {
                &self.pages[i]
            }
        } else {
            if self.pages.len() == self.room {
                self.pages.pop_front();
            }
            let page = self.load_page(store, key)?;
            self.pages.push_back(page);
            self.stats.loads += 1;
            self.stats.peak_bytes = self
                .stats
                .peak_bytes
                .max(self.pages.iter().map(|p| p.bytes).sum());
            self.pages.back().unwrap()
        };
        Ok(page)
    }

    /// What stands on one region's ground, worked out once for a layout.
    pub(super) fn tile(
        &mut self,
        store: &Store,
        nav: &Arc<super::Navigation>,
        revision: i64,
        key: Key,
    ) -> std::result::Result<Arc<Tile>, String> {
        let same = |held: &&mut (Arc<_>, i64, _)| Arc::ptr_eq(&held.0, nav) && held.1 == revision;
        if let Some((.., tiles)) = self.tiles.as_mut().filter(same) {
            if let Some(tile) = tiles.get(&key) {
                return Ok(tile.clone());
            }
        } else {
            self.tiles = None;
        }
        let tile = Arc::new(forecast::stands::tile(self, store, nav, revision, key)?);
        let new = || (nav.clone(), revision, Tiles::new());
        let (.., tiles) = self.tiles.get_or_insert_with(new);
        tiles.insert(key, tile.clone());
        Ok(tile)
    }

    /// Where a wall's tower stands, and its plan. None if it does not.
    pub(super) fn tower(
        &mut self,
        store: &Store,
        id: &str,
        revision: i64,
    ) -> std::result::Result<Option<(DVec2, DVec2)>, String> {
        let owner = store.site_owner(id).map_err(|e| e.to_string())?;
        let Some(key) = owner else { return Ok(None) };
        let page = self.page(store, key, revision);
        let page = page.map_err(|e| e.to_string())?;
        let site = page.sites.iter().find(|(name, _)| name == id);
        let tower = site
            .filter(|(_, s)| (s.barrier.as_ref()).is_some_and(|b| b.piece == crate::Piece::Tower));
        Ok(tower.map(|(_, s)| (s.center, s.size)))
    }

    /// Whether the site `id` carries a wheel built to run on a race that
    /// the water of its region, as streamed, does not turn.
    pub(crate) fn stands_still(
        &mut self,
        store: &Store,
        key: Key,
        revision: i64,
        id: &str,
    ) -> Result<bool> {
        let page = self.page(store, key, revision)?;
        let Some((_, site)) = page.sites.iter().find(|(name, _)| name == id) else {
            return Ok(false);
        };
        Ok(site.stalled(|p| page.grid.water_within(p)))
    }

    // One storage turn per page. A save can invalidate the next turn;
    // never publish the prefix of a cast.
    pub fn step(&mut self, store: &Store) -> Result<Option<Reading>> {
        let Some(mut q) = self.active.take() else {
            return Ok(None);
        };
        let side = self.side;
        let key = q.next().ok_or("physical read has no owner")?;
        let page = self.page(store, key, q.revision)?;
        let result = q.visit(side, page, &mut 0)?;
        let capacity = match (&result, &q.question) {
            (Some(Reading::Sweep { impacts }), _) | (None, Question::Sweep(_, impacts)) => {
                impacts.capacity()
            }
            _ => 0,
        };
        let work = Query::work_bytes(capacity);
        self.stats.peak_work = self.stats.peak_work.max(work);
        if result.is_none() {
            self.active = Some(q);
        }
        Ok(result)
    }
}
