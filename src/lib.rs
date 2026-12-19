//! The same command surface is available in-process and over JSON Lines.
mod preview;
mod render;
mod routes;
#[cfg(feature = "viewer")]
pub mod viewer;

use glam::DVec2;
pub use render::{Camera, Capture};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Add or replace a major road. Points are [x, z] in metres.
    Road {
        id: String,
        points: Vec<[f64; 2]>,
    },
    /// Add or replace a rectangular footprint. Omit door for an obstacle.
    Site {
        id: String,
        center: [f64; 2],
        size: [f64; 2],
        door: Option<Side>,
    },
    Remove {
        id: String,
    },
    Reset {},
    /// Return all authored geometry and derived paths.
    Inspect {},
    /// Return a top-down SVG of the same geometry used by inspect.
    Preview {},
    /// Render this layout to an offscreen 3D PNG. The camera applies to this request only.
    Capture {
        #[serde(default)]
        camera: Camera,
    },
    /// Hit-test visible site geometry at a pixel measured from the top left.
    Pick {
        #[serde(default)]
        camera: Camera,
        pixel: [f32; 2],
    },
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    North,
    East,
    South,
    West,
}

#[derive(Clone, Debug, Serialize)]
pub struct Site {
    pub center: DVec2,
    pub size: DVec2,
    pub door: Option<Side>,
}

#[derive(Clone, Default, Debug, Serialize)]
pub struct World {
    roads: BTreeMap<String, Vec<DVec2>>,
    sites: BTreeMap<String, Site>,
}

/// One isolated command stream. Layout queries never require an adapter.
#[derive(Default)]
pub struct Session {
    pub world: World,
    renderer: Option<render::Renderer>,
}

#[derive(Debug, Serialize)]
pub struct Snapshot<'a> {
    #[serde(flatten)]
    pub world: &'a World,
    pub paths: BTreeMap<&'a str, Option<Vec<DVec2>>>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Reply<'a> {
    Applied,
    Snapshot(Snapshot<'a>),
    Preview {
        svg: String,
    },
    Capture(Capture),
    Pick {
        site: Option<String>,
        ground: [f32; 2],
    },
}

fn validate_id(id: &str) -> Result<(), &'static str> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        return Err("id must be 1..64 ASCII letters, digits, underscores or hyphens");
    }
    Ok(())
}

fn in_bounds(point: DVec2) -> bool {
    point.is_finite() && point.abs().max_element() <= 10_000.0
}

impl World {
    pub fn snapshot(&self) -> Snapshot<'_> {
        Snapshot {
            world: self,
            paths: routes::connect(self),
        }
    }
}

impl Session {
    /// Validate the complete edit before replacing any existing geometry.
    pub fn execute(&mut self, command: Command) -> Result<Reply<'_>, String> {
        let world = &mut self.world;
        match command {
            Command::Road { id, points } => {
                validate_id(&id)?;
                if world.sites.contains_key(&id) {
                    return Err("id already used by a site".into());
                }
                let points: Vec<_> = points.into_iter().map(DVec2::from).collect();
                if points.len() < 2 || !points.iter().copied().all(in_bounds) {
                    return Err("road requires at least two points within +/-10000 m".into());
                }
                if points.windows(2).any(|p| p[0].distance(p[1]) < 0.01) {
                    return Err("road segments must be at least 0.01 m long".into());
                }
                if world.sites.values().any(|s| s.blocks(&points)) {
                    return Err("road would intersect a site or its setback".into());
                }
                world.roads.insert(id, points);
            }
            Command::Site {
                id,
                center,
                size,
                door,
            } => {
                validate_id(&id)?;
                if world.roads.contains_key(&id) {
                    return Err("id already used by a road".into());
                }
                let site = Site {
                    center: center.into(),
                    size: size.into(),
                    door,
                };
                if !in_bounds(site.center) || !in_bounds(site.size) || site.size.min_element() < 1.0
                {
                    return Err(
                        "site center must be within +/-10000 m and dimensions in 1..10000 m".into(),
                    );
                }
                if world
                    .sites
                    .iter()
                    .any(|(key, other)| key != &id && site.crowds(other))
                {
                    return Err("sites require 1.5 m of clearance".into());
                }
                if world.roads.values().any(|road| site.blocks(road)) {
                    return Err("site would overlap a road or its setback".into());
                }
                world.sites.insert(id, site);
            }
            Command::Remove { id } => {
                if world.sites.remove(&id).is_none() && world.roads.remove(&id).is_none() {
                    return Err("unknown id".into());
                }
            }
            Command::Reset {} => *world = World::default(),
            Command::Inspect {} => return Ok(Reply::Snapshot(world.snapshot())),
            Command::Preview {} => {
                return Ok(Reply::Preview {
                    svg: world.snapshot().svg(),
                });
            }
            Command::Pick { camera, pixel } => {
                let camera = camera.resolve()?;
                if !pixel
                    .iter()
                    .zip(camera.size)
                    .all(|(&p, limit)| (0.0..limit as f32).contains(&p))
                {
                    return Err("pixel is outside the camera image".into());
                }
                let pixel = pixel.into();
                return Ok(Reply::Pick {
                    site: render::pick(world, camera, pixel),
                    ground: camera.ground(pixel).to_array(),
                });
            }
            Command::Capture { camera } => {
                let camera = camera.resolve()?;
                let renderer = match &mut self.renderer {
                    Some(renderer) => renderer,
                    None => self.renderer.insert(render::Renderer::new()?),
                };
                return renderer
                    .capture(&world.snapshot(), camera)
                    .map(Reply::Capture);
            }
        }
        Ok(Reply::Applied)
    }
}
