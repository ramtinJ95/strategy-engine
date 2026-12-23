//! Generated ground cover, the last layer of an editable plan.
//!
//! A plan bakes in causal order: land (relief, fills, bench), then water
//! (spillway and runoff), then the authored places and routes, then cover.
//! Each layer is a function of the layers before it plus its own inputs,
//! so the committed world always equals the layers evaluated in order.
//! `Session::apply` is the single entry point: every land, water or
//! authored edit lifts the cover, applies the edit, and plants it again.
//! Land and water must fit around authored things; cover gives way.
//!
//! Ownership is explicit. A slot is cover while its site matches what the
//! generator placed there. A command that names a slot makes it authored,
//! and so does editing it by hand in the exported JSON.
use super::{Landscape, Recipe};
use crate::World;
use crate::fingerprint::{Canonical, Section};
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
    /// Generated slot ID → stamp of the site placed there, or "" while the
    /// slot finds no room. A slot missing here, or whose site no longer
    /// matches its stamp, is authored.
    slots: BTreeMap<String, String>,
    /// Lifted off the map while an edit to an earlier layer is evaluated.
    #[serde(skip)]
    #[schemars(skip)]
    lifted: bool,
}

fn stamp(site: &crate::Site) -> String {
    let mut section = Section::new("cover");
    site.feed(&mut section);
    let mut hex = section.finish();
    // 64 bits detects an edit; the full digest would bloat every export.
    hex.truncate(16);
    hex
}

impl Cover {
    /// Take the generated sites off `sites`, keeping each slot's stamp so
    /// it plants again. A slot the edit names, or whose site no longer
    /// matches its stamp, is authored from now on and its site stays.
    fn lift<T>(
        &mut self,
        sites: &mut BTreeMap<String, T>,
        plan: fn(&T) -> &crate::Site,
        named: Option<&str>,
    ) {
        self.lifted = true;
        self.slots.retain(|id, value| {
            if Some(id.as_str()) == named {
                return false;
            }
            match sites.get(id) {
                Some(site) if *value == stamp(plan(site)) => {
                    sites.remove(id);
                    true
                }
                // Edited by hand, or removed from an imported plan.
                Some(_) => false,
                None => value.is_empty(),
            }
        });
    }

    /// Lift the cover recorded in an imported plan before its authored
    /// layers are checked: a generated position is derived, not an input,
    /// so it can never refuse the plan.
    pub(crate) fn lift_plan(&mut self, sites: &mut BTreeMap<String, crate::Site>) {
        self.lift(sites, |s| s, None);
    }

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
            lifted: false,
        };
        cover.slots = cover.ids().map(|id| (id, String::new())).collect();
        cover.stamp(world);
        cover
    }

    fn stamp(&mut self, world: &World) {
        for (id, value) in &mut self.slots {
            *value = world
                .sites
                .get(id)
                .map_or_else(String::new, |s| stamp(&s.plan));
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

    fn owns(&self, world: &World, id: &str) -> bool {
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

    /// Take the generated cover off the map before an edit to an earlier
    /// layer. A slot the edit names becomes authored and stays.
    pub(crate) fn lift_cover(&mut self, named: Option<&str>) {
        if let Some(cover) = &mut self.cover {
            cover.lift(&mut self.sites, |s| &s.plan, named);
        }
    }

    /// Plant every lifted slot around the layers before it. Cover never
    /// vetoes an edit: a slot without room waits empty until there is.
    pub(crate) fn plant_cover(&mut self) -> Result<(), String> {
        let Some(mut cover) = self.cover.take() else {
            return Ok(());
        };
        // An authored site or road may have taken a slot's name.
        cover
            .slots
            .retain(|id, _| !self.sites.contains_key(id) && !self.roads.contains_key(id));
        cover
            .recipe(self)?
            .scatter_where(self, |id| cover.slots.contains_key(id));
        cover.stamp(self);
        cover.lifted = false;
        self.cover = Some(cover);
        Ok(())
    }

    /// A candidate still being evaluated: its generated cover is lifted.
    pub(crate) fn cover_lifted(&self) -> bool {
        self.cover.as_ref().is_some_and(|c| c.lifted)
    }
}

#[cfg(test)]
mod tests {
    use crate::{Command, Session};

    fn river() -> Session {
        let mut session = Session::default();
        session
            .execute(
                serde_json::from_str(include_str!("../../tests/fixtures/river-pass.jsonl"))
                    .unwrap(),
            )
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
            bench: None,
        }
    }

    fn sites(world: &crate::World) -> String {
        serde_json::to_string(&world.sites).unwrap()
    }

    #[test]
    fn cover_follows_every_earlier_layer_and_returns_with_it() {
        let mut session = river();
        let original = session.world.clone();
        assert_eq!(original.cover_ids().count(), 240 + 64);
        // Moving a tree makes it authored and replants the rest around it.
        let mut moved = original.sites["tree46"].plan.clone();
        assert_eq!(moved.center.to_array(), [25.25, 74.]);
        moved.center.x += 10.;
        let site = Command::Site {
            id: "tree46".into(),
            site: moved,
        };
        session.execute(site).unwrap();
        let edited = session.world.clone();
        assert!(!edited.is_cover("tree46"));
        assert_eq!(edited.cover_ids().count(), 240 + 64 - 1);
        // Unchanged inputs give the same world: it is a function of them.
        session.execute(terrain(&session, 73)).unwrap();
        assert_eq!(sites(&session.world), sites(&edited));
        session.execute(terrain(&session, 74)).unwrap();
        let reseeded = session.world.clone();
        let replanted = edited
            .cover_ids()
            .filter(|id| reseeded.sites[*id].center != edited.sites[*id].center)
            .count();
        assert!(replanted > 0, "cover did not follow the new land");
        assert_eq!(plan(&reseeded, "tree46"), plan(&edited, "tree46"));
        for id in ["plot1", "plot2", "plot3", "plot4"] {
            assert_eq!(plan(&reseeded, id), plan(&original, id), "{id}");
        }
        assert_eq!(reseeded.roads, original.roads);
        session.execute(terrain(&session, 73)).unwrap();
        assert_eq!(sites(&session.world), sites(&edited));
        // The plan exports and reopens with the same ownership.
        let mut reopened = Session::default();
        reopened
            .execute(Command::Map {
                plan: serde_json::from_value(serde_json::to_value(&session.world).unwrap())
                    .unwrap(),
            })
            .unwrap();
        assert!(reopened.world.cover_ids().eq(session.world.cover_ids()));
        // The same move made in the file opens as the world the command
        // made, so an unchanged edit after the import changes nothing.
        let mut file = serde_json::to_value(&original).unwrap();
        file["sites"]["tree46"]["center"] = serde_json::json!([35.25, 74.]);
        let mut imported = Session::default();
        imported
            .execute(Command::Map {
                plan: serde_json::from_value(file).unwrap(),
            })
            .unwrap();
        assert_eq!(sites(&imported.world), sites(&edited));
        assert!(imported.world.cover_ids().eq(edited.cover_ids()));
        imported.execute(terrain(&imported, 73)).unwrap();
        assert_eq!(sites(&imported.world), sites(&edited));
        // Saved cover never refuses a plan: new land, or an authored site
        // over a saved tree, opens as the world the command makes.
        let mut rock = original.sites["rock2"].plan.clone();
        rock.center = [25.25, 74.].into();
        let mut land = serde_json::to_value(&original).unwrap();
        land["relief"]["seed"] = 74.into();
        let mut place = serde_json::to_value(&original).unwrap();
        place["sites"]["rock2"]["center"] = serde_json::json!([25.25, 74.]);
        let mut session = river();
        let reseed = terrain(&session, 74);
        let site = Command::Site {
            id: "rock2".into(),
            site: rock,
        };
        for (file, command) in [(land, reseed), (place, site)] {
            let mut imported = Session::default();
            imported
                .execute(Command::Map {
                    plan: serde_json::from_value(file).unwrap(),
                })
                .unwrap();
            session.world = original.clone();
            session.execute(command).unwrap();
            assert_eq!(sites(&imported.world), sites(&session.world));
        }
    }

    #[test]
    fn a_candidate_preview_answers_what_the_commit_does() {
        let mut session = river();
        // Rock2 onto tree46: the commit replants the tree elsewhere.
        let mut rock = session.world.sites["rock2"].plan.clone();
        rock.center = [25.25, 74.].into();
        let preview = |session: &mut Session| {
            let edit = crate::candidate::CandidateEdit::Site {
                id: "rock2".into(),
                site: rock.clone().into(),
            };
            let route = Command::CandidateRoute {
                edit,
                from: "plot1".into(),
                to: "plot2".into(),
                speed: 2.,
                width: 0.8,
                height: 1.8,
            };
            serde_json::to_string(&session.execute(route).unwrap()).unwrap()
        };
        let before = preview(&mut session);
        assert!(before.contains(r#""status":"routed""#), "{before}");
        let site = Command::Site {
            id: "rock2".into(),
            site: rock.clone(),
        };
        session.execute(site).unwrap();
        assert_ne!(
            session.world.sites["tree46"].center.to_array(),
            [25.25, 74.]
        );
        assert_eq!(preview(&mut session), before);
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

    #[test]
    fn replanted_cover_uses_the_authored_ground_rules_and_reopens() {
        let mut session = Session::default();
        let recipe = r#"{"op":"generate","recipe":{"seed":73,"landscape":"highlands","side":192,"homes":0,"trees":0,"rocks":1}}"#;
        session
            .execute(serde_json::from_str(recipe).unwrap())
            .unwrap();
        let mut plan = serde_json::to_value(&session.world).unwrap();
        plan["relief"]["peak"] = 1.into();
        plan["fills"] = serde_json::json!([{"toe":[-17,0],"end":[-13,4],"top":2}]);
        session
            .execute(Command::Map {
                plan: serde_json::from_value(plan).unwrap(),
            })
            .unwrap();
        let relief = crate::Relief {
            side: 96,
            ..session.world.relief.as_ref().unwrap().plan
        };
        session.execute(Command::Relief { plan: relief }).unwrap();
        assert!(session.world.is_cover("rock1"));
        // A world the engine just produced always reopens from its plan.
        let plan = serde_json::to_value(&session.world).unwrap();
        Session::default()
            .execute(Command::Map {
                plan: serde_json::from_value(plan).unwrap(),
            })
            .unwrap();
    }

    #[test]
    fn walls_are_authored_and_cover_gives_way_to_them() {
        let mut session = river();
        for id in ["plot1", "plot2", "plot3", "plot4"] {
            session.execute(Command::Remove { id: id.into() }).unwrap();
        }
        // A tower, a curtain and a gate across the pass road.
        let wall = Command::Wall {
            id: "w".into(),
            points: [[-6, -2], [-6, -6], [4, -6]],
            openings: vec![[0, -6]],
            kit: crate::barrier::default_kit(),
            top: None,
        };
        session.execute(wall).unwrap();
        // An authored boulder on a generated tree: the tree gives way.
        let tree = session.world.sites["tree10"].plan.clone();
        let mut boulder = crate::Site::new(tree.center.to_array(), [2.; 2], None);
        boulder.prop = Some(crate::Prop::Boulder);
        let id = "boulder".to_string();
        session
            .execute(Command::Site { id, site: boulder })
            .unwrap();
        assert_ne!(session.world.sites["tree10"].center, tree.center);
        let defences = |world: &crate::World| {
            let walls = world.sites.iter().filter(|(_, s)| s.defence());
            serde_json::to_string(&walls.collect::<Vec<_>>()).unwrap()
        };
        let before = session.world.clone();
        assert_eq!(defences(&before).matches("\"barrier\"").count(), 5);
        // New land keeps the wall; replanted cover keeps clear of it.
        session.execute(terrain(&session, 74)).unwrap();
        let world = &session.world;
        assert_eq!(defences(world), defences(&before));
        for id in world.cover_ids() {
            world.check_plot(id, &world.sites[id]).unwrap();
        }
        // The walled plan reopens as itself, admitted with its cover.
        let mut reopened = Session::default();
        reopened
            .execute(Command::Map {
                plan: serde_json::from_value(serde_json::to_value(world).unwrap()).unwrap(),
            })
            .unwrap();
        assert_eq!(sites(&reopened.world), sites(world));
        // Banks rising under it do not refuse a kit that stands on slopes:
        // every piece is seated again, down to the lowest ground under it.
        let narrow = crate::Relief {
            half_pass: 4,
            peak: 16.,
            ..world.relief.as_ref().unwrap().plan
        };
        session.execute(Command::Relief { plan: narrow }).unwrap();
        let world = &session.world;
        assert_eq!(defences(world), defences(&before));
        let field = world.relief.as_ref().unwrap();
        let mut sloped = 0;
        for site in world.sites.values().filter(|s| s.defence()) {
            let ground = site.parcel(0.).corners().map(|p| field.height(p));
            let low = ground.into_iter().fold(f64::INFINITY, f64::min);
            let high = ground.into_iter().fold(f64::NEG_INFINITY, f64::max);
            assert!(site.model.bounds[0].y <= low + 1e-3);
            sloped += usize::from(high - low > 0.1);
        }
        assert!(sloped > 0);
    }

    #[test]
    fn a_refused_command_leaves_the_whole_session_as_it_was() {
        // A gated wall across the pass, a spur road closed and a grain
        // carrier under way: the session state every refusal must leave alone.
        let underway = || {
            let mut session = river();
            for id in ["plot1", "plot4"] {
                session.execute(Command::Remove { id: id.into() }).unwrap();
            }
            let wall = Command::Wall {
                id: "w".into(),
                points: [[-6, -2], [-6, -6], [4, -6]],
                openings: vec![[0, -6]],
                kit: crate::barrier::default_kit(),
                top: None,
            };
            session.execute(wall).unwrap();
            for line in [
                r#"{"op":"road","id":"spur","points":[[0,20],[6,20]]}"#,
                r#"{"op":"road_closure","id":"spur","action":"close"}"#,
            ] {
                session
                    .execute(serde_json::from_str(line).unwrap())
                    .unwrap();
            }
            let supply = r#"{"op":"supply","plan":{"crews":[{"home":"plot3","count":1}],
                "stock":[{"site":"plot3","good":"grain","units":1}],
                "requests":[{"from":"plot3","to":"plot2","good":"grain","units":1}]}}"#;
            session
                .execute(serde_json::from_str(supply).unwrap())
                .unwrap();
            session.execute(Command::Step { ticks: 120 }).unwrap();
            session
        };
        let state = |session: &mut Session| {
            let print = session.execute(Command::Fingerprint {}).unwrap();
            let print = serde_json::to_string(&print).unwrap();
            let world = serde_json::to_string(&session.world).unwrap();
            (world, session.closed_road.clone(), print)
        };
        let mut session = underway();
        let before = state(&mut session);
        assert_eq!(before.1.as_deref(), Some("spur"));
        let world = &session.world;
        let mut askew = serde_json::to_value(world).unwrap();
        askew["roads"]["gate2"] = serde_json::json!([[-3, -10], [3, -2]]);
        let mut onto_plot2 = world.sites["plot3"].plan.clone();
        onto_plot2.center = world.sites["plot2"].center;
        let narrow = crate::Relief {
            half_pass: 4,
            peak: 16.,
            ..world.relief.as_ref().unwrap().plan
        };
        let refused = [
            Command::Map {
                plan: serde_json::from_value(askew).unwrap(),
            },
            Command::Relief { plan: narrow },
            Command::Site {
                id: "plot3".into(),
                site: onto_plot2,
            },
            Command::Wall {
                id: "w2".into(),
                points: [[0, 2], [0, 6], [10, 6]],
                openings: vec![],
                kit: crate::barrier::default_kit(),
                top: None,
            },
            Command::FitOpening {
                wall: "w".into(),
                at: [0, -6],
            },
        ];
        for command in refused {
            let label = format!("{command:?}").chars().take(40).collect::<String>();
            assert!(session.execute(command).is_err(), "{label}");
            assert!(state(&mut session) == before, "{label} changed the session");
        }
        // The carrier carries on exactly as in a session that never saw them.
        let mut twin = underway();
        for s in [&mut session, &mut twin] {
            s.execute(Command::Step { ticks: 60 }).unwrap();
        }
        assert!(state(&mut session) == state(&mut twin));
    }
}
