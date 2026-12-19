//! The same command surface is available in-process and over JSON Lines.
mod preview;
mod routes;

use glam::DVec2;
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
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    North,
    East,
    South,
    West,
}

#[derive(Debug, Serialize)]
pub struct Site {
    pub center: DVec2,
    pub size: DVec2,
    pub door: Option<Side>,
}

#[derive(Default, Debug, Serialize)]
pub struct World {
    roads: BTreeMap<String, Vec<DVec2>>,
    sites: BTreeMap<String, Site>,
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
    Preview { svg: String },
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

    /// Validate the complete edit before replacing any existing geometry.
    pub fn execute(&mut self, command: Command) -> Result<Reply<'_>, &'static str> {
        match command {
            Command::Road { id, points } => {
                validate_id(&id)?;
                if self.sites.contains_key(&id) {
                    return Err("id already used by a site");
                }
                let points: Vec<_> = points.into_iter().map(DVec2::from).collect();
                if points.len() < 2 || !points.iter().copied().all(in_bounds) {
                    return Err("road requires at least two points within +/-10000 m");
                }
                if points.windows(2).any(|p| p[0].distance(p[1]) < 0.01) {
                    return Err("road segments must be at least 0.01 m long");
                }
                if self.sites.values().any(|s| s.blocks(&points)) {
                    return Err("road would intersect a site or its setback");
                }
                self.roads.insert(id, points);
            }
            Command::Site {
                id,
                center,
                size,
                door,
            } => {
                validate_id(&id)?;
                if self.roads.contains_key(&id) {
                    return Err("id already used by a road");
                }
                let site = Site {
                    center: center.into(),
                    size: size.into(),
                    door,
                };
                if !in_bounds(site.center) || !in_bounds(site.size) || site.size.min_element() < 1.0
                {
                    return Err(
                        "site center must be within +/-10000 m and dimensions in 1..10000 m",
                    );
                }
                if self
                    .sites
                    .iter()
                    .any(|(key, other)| key != &id && site.crowds(other))
                {
                    return Err("sites require 1.5 m of clearance");
                }
                if self.roads.values().any(|road| site.blocks(road)) {
                    return Err("site would overlap a road or its setback");
                }
                self.sites.insert(id, site);
            }
            Command::Remove { id } => {
                if self.sites.remove(&id).is_none() && self.roads.remove(&id).is_none() {
                    return Err("unknown id");
                }
            }
            Command::Reset {} => *self = Self::default(),
            Command::Inspect {} => return Ok(Reply::Snapshot(self.snapshot())),
            Command::Preview {} => {
                return Ok(Reply::Preview {
                    svg: self.snapshot().svg(),
                });
            }
        }
        Ok(Reply::Applied)
    }
}
