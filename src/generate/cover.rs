//! Generated ground cover, the last layer of an editable plan.
//!
//! A plan bakes in causal order: land (relief, fills, bench), then water
//! (spillway and runoff), then the authored places and routes, then cover.
//! Each layer is a function of the layers before it plus its own inputs.
//! An edit re-derives its own layer and every later one, never an earlier
//! one: land and water must fit around authored sites and roads, and cover
//! is scattered again around all three.
//!
//! Ownership is explicit. A slot is cover only while its site still matches
//! what the generator placed there; editing it by command or by hand makes
//! it authored, and removing it is an authored removal.
use super::{Landscape, Recipe};
use crate::fingerprint::{Canonical, Section};
use crate::{Hydrology, Relief, Site, World};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cover {
    /// Per-slot random streams. A land edit keeps them, so a slot moves
    /// only where the new land, water or an authored site displaces it.
    #[schemars(range(max = 4294967295_u32))]
    seed: u32,
    #[schemars(range(max = 240))]
    trees: u8,
    #[schemars(range(max = 64))]
    rocks: u8,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    forest: bool,
    /// Generated slot ID → stamp of the site placed there. A slot that is
    /// missing, or whose site no longer matches, is authored.
    slots: BTreeMap<String, String>,
}

fn stamp(site: &Site) -> String {
    let mut section = Section::new("cover");
    site.feed(&mut section);
    let mut hex = section.finish();
    // 64 bits detects an edit; the full digest would bloat every export.
    hex.truncate(16);
    hex
}

impl Cover {
    fn ids(&self) -> impl Iterator<Item = String> {
        let trees = (1..=self.trees).map(|n| format!("tree{n}"));
        trees.chain((1..=self.rocks).map(|n| format!("rock{n}")))
    }

    /// Record every slot of a freshly built highland plan.
    pub(super) fn generated(recipe: Recipe, world: &World) -> Self {
        let mut cover = Self {
            seed: recipe.seed,
            trees: recipe.trees,
            rocks: recipe.rocks,
            forest: recipe.forest,
            slots: BTreeMap::new(),
        };
        cover.slots = cover.ids().map(|id| (id, String::new())).collect();
        cover.stamp(world);
        cover
    }

    fn stamp(&mut self, world: &World) {
        for (id, value) in &mut self.slots {
            *value = stamp(&world.sites[id].plan);
        }
    }

    /// The scatter recipe for this cover over the current land and water.
    fn recipe(&self, world: &World) -> Result<Recipe, String> {
        Ok(Recipe {
            seed: self.seed,
            landscape: Landscape::Highlands,
            side: world
                .relief
                .as_ref()
                .ok_or("cover requires relief")?
                .plan
                .side,
            trees: self.trees,
            rocks: self.rocks,
            forest: self.forest,
            hydrology: world.hydrology,
            ..Recipe::default()
        })
    }

    /// Check an imported plan. Stale stamps stay; ownership is read live.
    pub(crate) fn check(&self, world: &World) -> Result<(), String> {
        let (trees, rocks) = Landscape::Highlands.scenery_limits();
        if self.trees > trees || self.rocks > rocks {
            return Err(format!(
                "cover supports 0..{trees} trees and 0..{rocks} rocks"
            ));
        }
        self.recipe(world)?;
        let ids: std::collections::BTreeSet<_> = self.ids().collect();
        match self.slots.keys().find(|id| !ids.contains(*id)) {
            Some(id) => Err(format!("cover has no slot {id}")),
            None => Ok(()),
        }
    }

    pub(crate) fn owns(&self, world: &World, id: &str) -> bool {
        self.slots
            .get(id)
            .zip(world.sites.get(id))
            .is_some_and(|(value, site)| *value == stamp(&site.plan))
    }
}

impl World {
    /// Is this site generated cover rather than authored?
    pub fn is_cover(&self, id: &str) -> bool {
        self.cover.as_ref().is_some_and(|c| c.owns(self, id))
    }

    /// Generated cover slots currently on the map.
    pub fn cover_ids(&self) -> impl Iterator<Item = &str> {
        let cover = self.cover.as_deref();
        cover
            .into_iter()
            .flat_map(|c| c.slots.keys())
            .map(String::as_str)
            .filter(|id| self.is_cover(id))
    }

    /// Replace the land and water, then re-derive every later layer.
    /// Authored sites and roads are kept and must fit; cover follows.
    pub(crate) fn rebuild_from_land(
        &self,
        relief: Relief,
        hydrology: Option<Hydrology>,
    ) -> Result<World, String> {
        let mut next = self.clone();
        let cover = next.cover.take().map(|mut cover| {
            // Settle ownership first: edited slots become authored for good.
            cover.slots.retain(|id, _| self.is_cover(id));
            next.sites.retain(|id, _| !cover.slots.contains_key(id));
            cover
        });
        next.set_terrain(relief, hydrology)?;
        if let Some(mut cover) = cover {
            cover
                .recipe(&next)?
                .scatter_where(&mut next, |id| cover.slots.contains_key(id))
                .map_err(|e| format!("cover: {e}"))?;
            cover.stamp(&next);
            next.cover = Some(cover);
        }
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use crate::{Command, Session};

    fn river() -> Session {
        let mut session = Session::default();
        session
            .execute(serde_json::from_str(include_str!("../../scenes/river.jsonl")).unwrap())
            .unwrap();
        session
    }

    fn plan(world: &crate::World, id: &str) -> serde_json::Value {
        serde_json::to_value(&world.sites[id].plan).unwrap()
    }

    fn terrain(session: &Session, seed: u32) -> Command {
        let world = &session.world;
        Command::Terrain {
            relief: crate::Relief {
                seed,
                ..world.relief.as_ref().unwrap().plan
            },
            hydrology: world.hydrology.unwrap(),
        }
    }

    #[test]
    fn cover_follows_the_land_and_returns_with_it() {
        let mut session = river();
        let original = session.world.clone();
        assert_eq!(original.cover_ids().count(), 240 + 64);
        // An edited tree is authored: it keeps its place through the edit.
        let mut fir = original.sites["tree5"].plan.clone();
        fir.asset_seed = Some(1);
        session
            .execute(Command::Site {
                id: "tree5".into(),
                site: fir.clone(),
            })
            .unwrap();
        session.execute(terrain(&session, 74)).unwrap();
        let reseeded = session.world.clone();
        let moved = original
            .cover_ids()
            .filter(|id| reseeded.sites[*id].center != original.sites[*id].center)
            .count();
        assert!(moved > 0, "cover did not follow the new land");
        assert_eq!(reseeded.cover_ids().count(), 240 + 64 - 1);
        assert!(!reseeded.is_cover("tree5"));
        assert_eq!(
            plan(&reseeded, "tree5"),
            serde_json::to_value(&fir).unwrap()
        );
        for id in ["plot1", "plot2", "plot3", "plot4"] {
            assert_eq!(plan(&reseeded, id), plan(&original, id), "{id}");
        }
        assert_eq!(reseeded.roads, original.roads);
        // Cover is a function of its inputs: restoring the land restores it.
        session.execute(terrain(&session, 73)).unwrap();
        for id in original.cover_ids().filter(|id| *id != "tree5") {
            assert_eq!(plan(&session.world, id), plan(&original, id), "{id}");
        }
        // The plan exports and reopens with the same ownership.
        let mut reopened = Session::default();
        reopened
            .execute(Command::Map {
                plan: serde_json::from_value(serde_json::to_value(&session.world).unwrap())
                    .unwrap(),
            })
            .unwrap();
        assert!(reopened.world.cover_ids().eq(session.world.cover_ids()));
    }

    #[test]
    fn land_that_floods_an_authored_site_is_refused_with_cover_untouched() {
        let mut session = river();
        // Turn one generated rock into an authored site by hand in the JSON.
        let mut plan = serde_json::to_value(&session.world).unwrap();
        plan["sites"]["rock2"]["asset_seed"] = 1.into();
        session
            .execute(Command::Map {
                plan: serde_json::from_value(plan).unwrap(),
            })
            .unwrap();
        assert!(!session.world.is_cover("rock2"));
        let before = serde_json::to_vec(&session.world).unwrap();
        // Seed 74 runs the river over the authored rock.
        let error = session.execute(terrain(&session, 74)).unwrap_err();
        assert!(error.contains("rock2"), "{error}");
        assert!(serde_json::to_vec(&session.world).unwrap() == before);
    }
}
