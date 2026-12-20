//! A bounded working set over existing Highlands recipes. Baking and explicit
//! save/settle are barriers; focus and pump never wait for the storage worker.
mod large;
mod navigation;
mod physical;
mod storage;
pub(crate) use storage::identity;
#[cfg(feature = "viewer")]
pub(crate) mod view;
mod worker;

use crate::{
    Camera, Capture, PlacedSite, Recipe, Site,
    render::{Frame, Page, Renderer, Scene, StaticUpload},
    terrain::Lattice,
};
use glam::DVec2;
pub use navigation::Navigation;
pub use physical::{Forecast, Impact, Probe, Reading};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use worker::Worker;

const SIDE: i32 = 48;
const PREFETCH_LIMIT: f32 = (2 * SIDE - 1) as f32;
pub(crate) const SURVEY_TILT: f32 = 60.;
pub(crate) const SURVEY_MAX_SPAN: f32 = 72.;
type Key = [i32; 2];

fn start(side: i32, [x, z]: Key) -> DVec2 {
    DVec2::new((x * SIDE - side / 2).into(), (z * SIDE - side / 2).into())
}

// Generated scenery can extend onto the level ground just beyond the
// lattice. The nearest edge chunk owns those plots; queries stay in bounds.
fn owner(side: i32, at: DVec2) -> Key {
    at.to_array()
        .map(|n| ((n.floor() as i32 + side / 2) / SIDE).clamp(0, side / SIDE - 1))
}

fn check_point(side: i32, p: DVec2) -> Result<(), &'static str> {
    if !p.is_finite() || p.abs().max_element() > f64::from(side / 2) {
        return Err("point outside baked terrain");
    }
    Ok(())
}

pub fn bake(recipe: Recipe, path: &Path) -> Result<usize, String> {
    storage::bake(recipe, path, false).map_err(|e| e.to_string())
}

pub fn bake_with_navigation(recipe: Recipe, path: &Path) -> Result<usize, String> {
    storage::bake(recipe, path, true).map_err(|e| e.to_string())
}

#[derive(Debug, Deserialize, JsonSchema, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Door { id: String, angle: f32 },
    Prop { id: String, removed: bool },
}

impl Change {
    fn id(&self) -> &str {
        match self {
            Self::Door { id, .. } | Self::Prop { id, .. } => id,
        }
    }

    fn apply(&self, site: &mut Site) -> Result<bool, String> {
        match self {
            Self::Door { angle, .. } if site.door.is_some() && (0.0..=90.0).contains(angle) => {
                site.door_angle = Some(*angle);
                Ok(true)
            }
            Self::Prop { removed, .. } if site.prop.is_some() => Ok(!removed),
            _ => Err(format!("invalid change for {}", self.id())),
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    /// Replace the focus and up to four independent actor pins.
    Focus {
        at: [f64; 2],
        #[serde(default)]
        pins: Vec<[f64; 2]>,
    },
    /// Nonblocking. Publish at most one finished chunk.
    Pump {},
    /// Wait for all requested chunks. For tools, never a frame update.
    Settle {},
    Inspect {},
    Surface {
        at: [f64; 2],
    },
    Water {
        at: [f64; 2],
    },
    /// Commit all changes together, including changes to absent chunks.
    Save {
        changes: Vec<Change>,
    },
    Capture {},
    /// One terminal motion, without starting a trial. Requires --navigation.
    Forecast(Forecast),
    /// Prepare a complete solo walk before accepting its first tick.
    Travel(Forecast),
    /// Advance the prepared walk, without reading any region pages.
    Step {
        ticks: u32,
    },
    /// Headless physical read barrier. Requires --navigation.
    Probe {
        query: Probe,
    },
    /// Door-to-door itinerary only; no physical clearance check. Requires --navigation.
    Route {
        #[serde(deserialize_with = "route_id")]
        #[schemars(with = "String", length(min = 1, max = 64))]
        from: String,
        #[serde(deserialize_with = "route_id")]
        #[schemars(with = "String", length(min = 1, max = 64))]
        to: String,
    },
}

fn route_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    struct Id<'a>(#[serde(borrow)] std::borrow::Cow<'a, str>);
    let Id(id) = Id::deserialize(d)?;
    crate::validate_id(&id).map_err(serde::de::Error::custom)?;
    Ok(id.into_owned())
}

impl Action {
    pub fn schema() -> schemars::Schema {
        let mut generator = schemars::SchemaGenerator::default();
        generator.subschema_for::<NavigationReply>();
        generator.root_schema_for::<Self>()
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum NavigationReply {
    Route {
        via: Vec<crate::RoutePoint<'static>>,
    },
}

#[derive(Debug, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Reply<'a> {
    Regions {
        side: i32,
        revision: i64,
        focus: Option<DVec2>,
        pins: Vec<Key>,
        pending: Option<Key>,
        missing: Vec<Key>,
        ready: bool,
        resident: Vec<Key>,
        published: u64,
        evicted: u64,
        discarded: u64,
        gpu_bytes: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        sites: Option<BTreeMap<String, Site>>,
    },
    Surface {
        at: DVec2,
        elevation: f64,
        gradient: [f64; 2],
        owner: Key,
    },
    Water {
        owner: Key,
        #[serde(flatten)]
        sample: crate::terrain::Water,
    },
    Probe {
        revision: i64,
        reading: Reading,
    },
    Forecast(Box<crate::Motion>),
    Motion(&'a crate::Motion),
    Capture(Box<Capture>),
    #[serde(untagged)]
    Navigation(NavigationReply),
}

struct Chunk {
    grid: Lattice,
    sites: BTreeMap<String, PlacedSite>,
}
struct Resident {
    chunk: Chunk,
    pages: Vec<Page>,
}
struct Window {
    residents: BTreeMap<Key, Resident>,
    fixed: Vec<Page>,
    bounds: [f32; 2],
    upload: StaticUpload,
}
impl Scene for Window {
    fn pages(&self) -> impl Iterator<Item = &Page> {
        self.fixed
            .iter()
            .chain(self.residents.values().flat_map(|r| &r.pages))
    }
    fn height_bounds(&self) -> [f32; 2] {
        self.bounds
    }
    fn last_upload(&self) -> StaticUpload {
        self.upload
    }
}

pub struct Stream {
    cache: Cache,
    renderer: Option<Renderer>,
}

pub(crate) struct Cache {
    worker: Worker,
    navigation_enabled: bool,
    walk: Option<physical::Walk>,
    #[cfg(feature = "viewer")]
    overview: Option<Vec<u8>>,
    #[cfg(feature = "viewer")]
    pub(crate) spillway: Option<[i32; 2]>,
    window: Window,
    side: i32,
    revision: i64,
    focus: Option<DVec2>,
    pins: Vec<Key>,
    wanted: Vec<Key>,
    published: u64,
    evicted: u64,
    discarded: u64,
}

impl Stream {
    pub fn open(path: &Path, render: bool) -> Result<Self, String> {
        let renderer = render.then(Renderer::new).transpose()?;
        let cache = Cache::open(path, renderer.as_ref())?;
        Ok(Self { cache, renderer })
    }

    pub fn navigation(&self) -> Result<&Navigation, String> {
        self.cache.worker.navigation()
    }

    pub fn open_with_navigation(path: &Path) -> Result<Self, String> {
        let mut stream = Self::open(path, false)?;
        stream.navigation()?;
        stream.cache.navigation_enabled = true;
        Ok(stream)
    }

    pub fn execute(&mut self, action: Action) -> Result<Reply<'_>, String> {
        self.cache.execute(action, self.renderer.as_mut())
    }
}

impl Cache {
    pub(crate) fn open(path: &Path, renderer: Option<&Renderer>) -> Result<Self, String> {
        let (store, header) = storage::Store::open(path).map_err(|e| e.to_string())?;
        Self::from_store(store, header, renderer)
    }

    fn from_store(
        store: storage::Store,
        header: storage::Header,
        renderer: Option<&Renderer>,
    ) -> Result<Self, String> {
        let mut upload = StaticUpload::default();
        let fixed = if let Some(r) = renderer {
            let wet_side = header.recipe.hydrology.map(|_| header.recipe.side);
            let pages = r.region_base(&header.roads, &header.paths, wet_side)?;
            upload.terrain_bytes = pages[0].bytes();
            upload.ribbon_bytes = pages[1].bytes();
            pages
        } else {
            Vec::new()
        };
        Ok(Self {
            #[cfg(feature = "viewer")]
            overview: store.overview().map_err(|e| e.to_string())?,
            #[cfg(feature = "viewer")]
            spillway: header.recipe.hydrology.map(|h| h.spillway.at),
            navigation_enabled: false,
            walk: None,
            window: Window {
                residents: BTreeMap::new(),
                fixed,
                bounds: header.bounds,
                upload,
            },
            side: header.recipe.side.into(),
            revision: header.revision,
            worker: Worker::spawn(store, renderer.is_some(), header)?,
            focus: None,
            pins: Vec::new(),
            wanted: Vec::new(),
            published: 0,
            evicted: 0,
            discarded: 0,
        })
    }

    fn key(&self, p: DVec2) -> Result<Key, String> {
        check_point(self.side, p)?;
        Ok(owner(self.side, p))
    }

    fn focus(&mut self, at: DVec2, pins: Vec<[f64; 2]>, radius: f64) -> Result<(), String> {
        if pins.len() > 4 {
            return Err("at most four actor pins".into());
        }
        let center = self.key(at)?;
        let pins = pins
            .into_iter()
            .map(|p| self.key(p.into()))
            .collect::<Result<BTreeSet<_>, _>>()?;
        // Rank actor chunks ahead of the visible centre and its neighbours.
        // A wider lens can also request part of the second ring.
        let wanted = &mut self.wanted;
        wanted.clear();
        wanted.extend(pins.iter().copied());
        let [x, z] = center;
        let edge = 0..self.side / SIDE;
        let [left, north] = owner(self.side, at - DVec2::splat(radius));
        let [right, south] = owner(self.side, at + DVec2::splat(radius));
        for key in std::iter::once(center)
            .chain((z - 1..=z + 1).flat_map(|j| (x - 1..=x + 1).map(move |i| [i, j])))
            .chain((north..=south).flat_map(|j| (left..=right).map(move |i| [i, j])))
        {
            if edge.contains(&key[0]) && edge.contains(&key[1]) && !wanted.contains(&key) {
                wanted.push(key);
            }
        }
        // Retain the full second ring even when not requested.
        self.retain(|key| pins.contains(key) || (key[0] - x).abs().max((key[1] - z).abs()) <= 2);
        self.pins = pins.into_iter().collect();
        self.focus = Some(at);
        self.schedule()
    }

    fn retain(&mut self, keep: impl Fn(&Key) -> bool) {
        let residents = &mut self.window.residents;
        let n = residents.len();
        residents.retain(|key, _| keep(key));
        self.evicted += (n - residents.len()) as u64;
    }

    fn missing(&self) -> impl Iterator<Item = Key> + '_ {
        self.wanted
            .iter()
            .copied()
            .filter(|key| !self.window.residents.contains_key(key))
    }

    fn schedule(&mut self) -> Result<(), String> {
        if self.worker.pending.is_none() {
            let next = self.missing().next();
            if let Some(key) = next {
                self.worker.request(key, self.revision)?;
            }
        }
        Ok(())
    }

    fn pump(&mut self, renderer: Option<&Renderer>) -> Result<(), String> {
        self.schedule()?;
        if let Some((key, revision, result)) = self.worker.take()? {
            if revision != self.revision || !self.wanted.contains(&key) {
                self.discarded += 1;
            } else {
                let (chunk, meshes) = result?;
                let pages = if let Some(renderer) = renderer {
                    let (pages, upload) = renderer.region_pages(
                        meshes.expect("worker stages graphics for a rendering stream"),
                    )?;
                    self.window.upload = upload;
                    pages
                } else {
                    Vec::new()
                };
                self.window.residents.insert(key, Resident { chunk, pages });
                self.published += 1;
            }
            self.schedule()?;
        }
        Ok(())
    }

    fn grid(&self, at: DVec2) -> Result<(Key, &Lattice), String> {
        let key = self.key(at)?;
        let resident = self
            .window
            .residents
            .get(&key)
            .ok_or_else(|| format!("region {key:?} not resident"))?;
        Ok((key, &resident.chunk.grid))
    }

    fn settled(&self) -> bool {
        self.worker.pending.is_none() && self.missing().next().is_none()
    }

    fn execute(
        &mut self,
        action: Action,
        renderer: Option<&mut Renderer>,
    ) -> Result<Reply<'_>, String> {
        let inspect = matches!(action, Action::Inspect {});
        match action {
            Action::Focus { at, pins } => self.focus(at.into(), pins, 0.)?,
            Action::Pump {} => self.pump(renderer.as_deref())?,
            Action::Settle {} => {
                if self.focus.is_none() {
                    return Err("choose a focus first".into());
                }
                while !self.settled() {
                    self.worker.stage(None)?;
                    self.pump(renderer.as_deref())?;
                }
            }
            Action::Inspect {} => {}
            Action::Forecast(request) => {
                if !self.navigation_enabled {
                    return Err("forecast requires --regions --navigation".into());
                }
                let walk = self.worker.prepare(self.revision, request)?;
                return Ok(Reply::Forecast(Box::new(walk.motion.into_forecast())));
            }
            Action::Travel(request) => {
                if !self.navigation_enabled {
                    return Err("travel requires --regions --navigation".into());
                }
                let walk = self.worker.prepare(self.revision, request)?;
                return Ok(Reply::Motion(&self.walk.insert(walk).motion));
            }
            Action::Step { ticks } => {
                if !self.navigation_enabled {
                    return Err("step requires --regions --navigation".into());
                }
                let walk = crate::step_trial(self.walk.as_mut(), ticks)?;
                walk.motion.advance(ticks);
                return Ok(Reply::Motion(&walk.motion));
            }
            Action::Probe { query } => {
                if !self.navigation_enabled {
                    return Err("probe requires --regions --navigation".into());
                }
                self.worker.submit(self.revision, query)?;
                return Ok(Reply::Probe {
                    revision: self.revision,
                    reading: self.worker.finish(self.revision)?,
                });
            }
            Action::Route { from, to } => {
                use crate::network::Routing;
                let nav = self.worker.navigation()?;
                if !self.navigation_enabled {
                    return Err("route requires --regions --navigation".into());
                }
                crate::validate_id(&from)?;
                crate::validate_id(&to)?;
                let via = nav.route(&from, &to)?;
                return Ok(Reply::Navigation(NavigationReply::Route { via }));
            }
            Action::Water { at } => {
                let at = at.into();
                let (owner, grid) = self.grid(at)?;
                return Ok(Reply::Water {
                    owner,
                    sample: grid.water_at(at),
                });
            }
            Action::Surface { at } => {
                let at = at.into();
                let (owner, grid) = self.grid(at)?;
                // Central differences read the halo without requiring a
                // neighbouring page, including at a pinned boundary.
                let gradient =
                    [DVec2::X, DVec2::Y].map(|d| (grid.height(at + d) - grid.height(at - d)) * 0.5);
                return Ok(Reply::Surface {
                    at,
                    owner,
                    elevation: grid.height(at),
                    gradient,
                });
            }
            Action::Save { changes } => {
                let active = self
                    .walk
                    .as_ref()
                    .filter(|w| w.motion.moving())
                    .map(|w| w.owners.clone());
                let (revision, touched) = self.worker.save(changes, active)?;
                // Disjoint edits leave a moving walk valid. Clear terminal
                // results only after a successful edit, as in a resident trial.
                self.walk.take_if(|w| !w.motion.moving());
                self.revision = revision;
                self.retain(|key| !touched.contains(key));
                self.schedule()?;
            }
            Action::Capture {} => {
                let at = self.focus.ok_or("choose a focus first")?;
                if !self.settled() {
                    return Err("waiting for regions; pump or settle first".into());
                }
                // The fixed close lens keeps both receivers and casters
                // inside the loaded ring even at the edge of a cell.
                let camera = Camera {
                    target: at.as_vec2().to_array(),
                    target_y: self.grid(at)?.1.height(at) as f32,
                    span: 24.,
                    tilt: Some(65.),
                    size: [480, 320],
                    ..Camera::default()
                }
                .resolve()?;
                let renderer = renderer.ok_or("capture requires --regions --render")?;
                let image =
                    renderer.capture_scene(&self.window, camera, None, &Frame::default())?;
                return Ok(Reply::Capture(Box::new(image)));
            }
        }
        let sites = inspect.then(|| {
            self.window
                .residents
                .values()
                .flat_map(|r| &r.chunk.sites)
                .map(|(id, site)| (id.clone(), site.plan.clone()))
                .collect()
        });
        Ok(Reply::Regions {
            side: self.side,
            revision: self.revision,
            focus: self.focus,
            pins: self.pins.clone(),
            pending: self.worker.pending.map(|(key, _)| key),
            missing: self.missing().collect(),
            ready: self.focus.is_some() && self.settled(),
            resident: self.window.residents.keys().copied().collect(),
            published: self.published,
            evicted: self.evicted,
            discarded: self.discarded,
            gpu_bytes: self.window.pages().map(Page::bytes).sum(),
            sites,
        })
    }
}
