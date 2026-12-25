//! The authored world: placed sites and roads on land and water, and the
//! snapshot of derived roads and paths every query reads.
#[cfg(test)]
use crate::candidate;
use crate::{
    Cover, Crossing, CrownClearance, DeckPlan, Earthwork, Environment, Hydrology, PickCamera, Prop,
    Relief, Reply, Road, Site, SiteSupport, Terrace, dressing, geometry, in_bounds, network,
    render, routes, site::check_roof_lift, terrain, validate_id, validate_site,
};
use glam::DVec2;
use serde::Serialize;
use std::{collections::BTreeMap, sync::Arc};

/// Publish validated plan and derived geometry together. Only the plan is
/// exported. Cloned editor states share the immutable geometry until an edit.
#[derive(Clone, Debug, Serialize)]
#[serde(transparent)]
pub(crate) struct PlacedSite {
    pub(crate) plan: Site,
    #[serde(skip)]
    pub(crate) model: Arc<geometry::Model>,
    #[serde(skip)]
    pub(crate) support: Option<Arc<SiteSupport>>,
}

impl PlacedSite {
    /// A site whose rotor runs on a race cuts that race into the ground.
    pub(crate) fn shapes_ground(&self) -> bool {
        self.model.rotors.iter().any(|r| r.race.is_some())
    }

    /// A water drive needs moving water at its paddles, not just a
    /// nearby river. Use the same immersion and current as the renderer.
    pub(crate) fn stalled(&self, water: impl Fn(DVec2) -> Option<terrain::Water>) -> bool {
        let mut wheels = self.model.rotors.iter().filter(|r| r.race.is_some());
        wheels.clone().next().is_some() && wheels.all(|r| r.rate(&water) == 0.)
    }

    /// Stand each rotor that runs on a race on the `water` under it, or
    /// at its built height where there is none.
    pub(crate) fn seat(&mut self, water: impl Fn(DVec2) -> Option<terrain::Water>) {
        let hubs: Vec<_> = self
            .model
            .rotors
            .iter()
            .map(|r| {
                let surface = water(r.bottom())?.surface_elevation?;
                r.race.map(|_| surface as f32 - r.dip + r.radius)
            })
            .collect();
        let moved = |(r, hub): (&geometry::Rotor, &Option<f32>)| {
            r.race.is_some() && r.hub.y != hub.unwrap_or(r.rest)
        };
        if self.model.rotors.iter().zip(&hubs).any(moved) {
            let model = Arc::make_mut(&mut self.model);
            for (index, hub) in hubs.into_iter().enumerate() {
                if model.rotors[index].race.is_some() {
                    model.seat(index, hub);
                }
            }
        }
    }

    /// Build a site on `grid`, its rotors standing on the water there:
    /// every consumer that loads a site sees the same seat.
    pub(crate) fn assemble(
        id: &str,
        plan: Site,
        elevation: f32,
        grid: Option<&terrain::Lattice>,
    ) -> Self {
        let rise = grid.map_or(0., |g| g.crown_rise(&plan, elevation));
        let seat = grid.and_then(|g| g.seat(&plan, elevation));
        let model = Arc::new(match (&plan.barrier, seat) {
            (Some(barrier), Some(seat)) => geometry::Model::barrier(&plan, barrier, &seat),
            _ => {
                let holds = |g: &&terrain::Lattice| g.holds(plan.parcel(2.).bounds());
                let land = grid.filter(holds);
                let height = |p| land.map_or(elevation, |g| g.height(p) as f32);
                geometry::Model::on_land(id, &plan, elevation, rise, &height)
            }
        });
        let mut site = Self {
            plan,
            model,
            support: None,
        };
        if let Some(grid) = grid {
            site.seat(|p| grid.water_within(p));
        }
        site
    }

    pub(crate) fn owner(&self) -> &str {
        self.support.as_ref().map_or(terrain::GROUND, |s| &s.level)
    }

    // Legacy plots keep their 2D reservation. Explicit plots can overlap
    // a different walk surface only at a clear, validated opening.
    pub(crate) fn obstacle_on(&self, level: &str) -> bool {
        self.level.is_none() || self.owner() == level
    }

    /// Whether this site stands in the way of a resolved road, whichever
    /// of the two was placed first.
    pub(crate) fn bars(&self, road: &Road) -> bool {
        self.obstacle_on(road.level()) && self.crosses(road)
    }
}

impl std::ops::Deref for PlacedSite {
    type Target = Site;

    fn deref(&self) -> &Site {
        &self.plan
    }
}

#[derive(Clone, Default, Debug, Serialize)]
pub struct World {
    #[serde(skip_serializing_if = "Environment::is_default")]
    pub environment: Environment,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) spans: terrain::Spans,
    #[serde(flatten)]
    pub(crate) relief: Option<terrain::Field>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) hydrology: Option<Hydrology>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) terrace: Option<Terrace>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) auto_roads: bool,
    pub(crate) roads: BTreeMap<String, Road>,
    pub(crate) sites: BTreeMap<String, PlacedSite>,
    /// What is broken of the props set out beside buildings and streets.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) props: dressing::Damage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cover: Option<Box<Cover>>,
    /// A region map's relief plan and bench, when the baked field itself is
    /// not resident. Door approaches keep off the same ungraded ground.
    #[serde(skip)]
    pub(crate) graded: Option<(Relief, Option<terrain::Bench>)>,
    /// Deck obstacles in a local edit without a resident field.
    #[serde(skip)]
    pub(crate) streamed_decks: Option<Arc<Vec<terrain::Deck>>>,
}

#[derive(Debug, Serialize)]
pub struct Snapshot<'a> {
    #[serde(skip)]
    pub(crate) network: std::sync::OnceLock<Result<network::Network<'a>, String>>,
    #[serde(skip)]
    pub(crate) avoid_road: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed_road: Option<&'a str>,
    #[serde(flatten)]
    pub world: &'a World,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub generated_roads: Vec<Road>,
    pub paths: BTreeMap<&'a str, Option<Road>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stair_link: Option<[DVec2; 2]>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub crossings: BTreeMap<&'a str, Crossing>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub site_supports: BTreeMap<&'a str, &'a SiteSupport>,
}

impl Snapshot<'_> {
    pub(crate) fn roads(&self) -> impl Iterator<Item = &Road> {
        self.world
            .roads
            .iter()
            .filter(|(id, _)| {
                Some(id.as_str()) != self.closed_road && Some(id.as_str()) != self.avoid_road
            })
            .map(|(_, road)| road)
            .chain(&self.generated_roads)
    }
}

// Name the road a refusal is about, once: judging every road on the
// finished ground already names the one it refuses.
pub(crate) fn about_road(id: &str, e: String) -> String {
    if e.starts_with(&format!("road {id}: ")) {
        e
    } else {
        format!("road {id}: {e}")
    }
}

impl World {
    pub(crate) fn assemble(&self, id: &str, site: Site) -> PlacedSite {
        let elevation = self.surface(site.center).0 as f32;
        PlacedSite::assemble(
            id,
            site,
            elevation,
            self.relief.as_ref().map(|f| f.grid.as_ref()),
        )
    }

    pub(crate) fn place_road(
        &mut self,
        id: String,
        level: Option<String>,
        points: Vec<DVec2>,
        native: Option<(f64, bool)>,
    ) -> Result<(), String> {
        self.place_bed(id, level, points, native, None, None)
    }

    // A road with earthwork reshapes the ground, so its edits re-derive
    // the whole land from the base and refit every road and site.
    pub(crate) fn place_bed(
        &mut self,
        id: String,
        level: Option<String>,
        points: Vec<DVec2>,
        native: Option<(f64, bool)>,
        earthwork: Option<Earthwork>,
        deck: Option<DeckPlan>,
    ) -> Result<(), String> {
        self.check_line(&id, &points)?;
        if self.terrace.is_some_and(|t| t.blocks_road(&points)) {
            return Err("road would cross the terrace edge or stairs".into());
        }
        // Existing maps can have a deck named "native". A cart ribbon
        // follows the ground; it is not a new navigation level.
        let native = if level.as_deref() == Some("native") && !self.spans.contains_key("native") {
            // The kit decides what the ribbon carries: steps make a footway.
            let cart = deck.as_ref().is_none_or(DeckPlan::takes_carts);
            Some((routes::CART_WIDTH, cart))
        } else {
            native
        };
        let level = self.road_level(
            &points,
            if native.is_some() {
                Some(terrain::GROUND)
            } else {
                level.as_deref()
            },
        )?;
        if let Some(limits) = earthwork {
            if native != Some((routes::CART_WIDTH, true)) {
                return Err("earthwork requires a native cart road".into());
            }
            limits.check()?;
        }
        if deck.is_some() && native.is_none() {
            return Err("only a native road can be carried on a deck".into());
        }
        let reshape = earthwork.is_some() || self.roads.get(&id).is_some_and(Road::shapes_ground);
        let relay = deck.is_some() || self.decked();
        if let Some((width, cart)) = native {
            let field = self.relief.as_ref().ok_or("native road requires relief")?;
            if !reshape && !relay {
                field.check_native(&points, width, cart, deck.is_some())?;
            }
            if self.bank_at(points[0]).is_some() {
                return Err("native road cannot lie on a span bank".into());
            }
        } else if self
            .relief
            .as_ref()
            .is_some_and(|f| f.blocks_road(&points, routes::ROAD_RADIUS))
        {
            return Err("road would enter an ungraded relief band".into());
        }
        let road = match native {
            Some((native_width, cart)) => Road::Native {
                points,
                native_width,
                cart,
                earthwork,
                deck,
            },
            None => self.polyline(level, points),
        };
        self.insert_road(id, road, reshape, relay)
    }

    /// Lay a road of its own width on level ground, by the same rules as
    /// one of the common width.
    pub(crate) fn place_sized(
        &mut self,
        id: String,
        points: Vec<DVec2>,
        width: f64,
    ) -> Result<(), String> {
        self.check_line(&id, &points)?;
        if !Road::WIDTHS.contains(&width) {
            return Err("road width must be 1.2–4 m".into());
        }
        if !self.spans.is_empty() || self.terrace.is_some() {
            return Err("a road beside a span or terrace is 2 m wide".into());
        }
        let road = Road::level_ground(points, width);
        if (self.grading())
            .is_some_and(|(plan, bench)| plan.blocks_strip(&road, bench, road.radius()))
        {
            return Err("road would enter an ungraded relief band".into());
        }
        let reshape = self.roads.get(&id).is_some_and(Road::shapes_ground);
        let relay = self.decked();
        self.insert_road(id, road, reshape, relay)
    }

    pub(crate) fn check_line(&self, id: &str, points: &[DVec2]) -> Result<(), String> {
        validate_id(id)?;
        if self.spans.contains_key(id) {
            return Err("id already used by a span".into());
        }
        if self.sites.contains_key(id) {
            return Err("id already used by a site".into());
        }
        if points.len() < 2 || !points.iter().copied().all(in_bounds) {
            return Err("road requires at least two points within +/-10000 m".into());
        }
        if points.windows(2).any(|p| p[0].distance(p[1]) < 0.01) {
            return Err("road segments must be at least 0.01 m long".into());
        }
        Ok(())
    }

    pub(crate) fn insert_road(
        &mut self,
        id: String,
        road: Road,
        reshape: bool,
        relay: bool,
    ) -> Result<(), String> {
        // The resolved road, as placing a site judges it. An open or closed
        // gate frees a straight ground crossing; its leaves cut the routing
        // graph, never the pavement.
        self.check_barred(&road)?;
        // A bed reshapes the ground from the base land, and a deck carries
        // whatever rides it, so their candidates are always staged: a
        // refusal leaves the current world untouched.
        let edit = |next: &mut World| {
            next.roads.insert(id, road);
            if reshape {
                next.reshape()?;
            } else if relay {
                next.refit_decks()?;
            }
            Ok(())
        };
        if reshape || relay {
            self.stage(edit)
        } else {
            self.amend(edit)
        }
    }

    /// Refuse a road through a wall, a building, a tree or its setback.
    pub(crate) fn check_barred(&self, road: &Road) -> Result<(), String> {
        match self.sites.values().find(|s| s.bars(road)) {
            None => Ok(()),
            Some(site) if !site.defence() => {
                Err("road would intersect a site or its setback".into())
            }
            Some(_) => Err("a road can cross a wall only straight through a gate".into()),
        }
    }

    pub(crate) fn decked(&self) -> bool {
        self.relief.as_ref().is_some_and(|f| !f.decks.is_empty())
    }

    // Lay every deck again for the current roads. Admission then judges
    // every leg against them: removing or moving a deck can strand a road
    // that rode it.
    pub(crate) fn refit_decks(&mut self) -> Result<(), String> {
        match self.relief.as_mut() {
            Some(field) => field.lay_decks(&self.roads),
            None => Ok(()),
        }
    }

    pub(crate) fn reshape(&mut self) -> Result<(), String> {
        let plan = self
            .relief
            .as_ref()
            .ok_or("earthwork requires relief")?
            .plan;
        self.set_terrain(plan, self.hydrology)
    }

    pub(crate) fn remove(&mut self, id: &str) -> Result<(), String> {
        if self.sites.contains_key(id) {
            return self.edit_site(id.to_owned(), None);
        }
        let Some(road) = self.roads.get(id) else {
            return Err("unknown id".into());
        };
        let reshape = road.shapes_ground();
        let relay = self.decked();
        let edit = |next: &mut World| {
            next.roads.remove(id);
            if reshape {
                next.reshape()?;
            } else if relay {
                next.refit_decks()?;
            }
            Ok(())
        };
        if reshape || relay {
            self.stage(edit)
        } else {
            self.amend(edit)
        }
    }

    /// Keep the earlier geometry of every site that was rebuilt to the
    /// same model, so the renderer reuploads only what actually changed.
    pub(crate) fn share_models(&mut self, before: &World) {
        for (id, site) in &mut self.sites {
            if let Some(old) = before.sites.get(id)
                && !Arc::ptr_eq(&old.model, &site.model)
                && old.model == site.model
            {
                site.model = old.model.clone();
            }
        }
    }

    pub(crate) fn place(&mut self, id: String, site: Site) -> Result<(), String> {
        let placed = self.replacement(&id, site)?;
        self.edit_site(id, Some(placed))
    }

    pub(crate) fn edit_site(
        &mut self,
        id: String,
        placed: Option<PlacedSite>,
    ) -> Result<(), String> {
        let defence = placed.as_ref().is_some_and(|s| s.defence());
        // A race reshapes the ground from the base land, like a road bed.
        let reshape = self.relief.is_some()
            && (placed.as_ref().is_some_and(PlacedSite::shapes_ground)
                || self.sites.get(&id).is_some_and(PlacedSite::shapes_ground));
        let edit = |next: &mut World| {
            if let Some(site) = placed {
                next.sites.insert(id, site);
            } else {
                next.sites.remove(&id);
                (next.props).retain(|prop, _| dressing::host(prop) != Some(&*id));
            }
            if reshape {
                next.reshape()?;
            }
            Ok(())
        };
        if defence || reshape {
            self.stage(edit)
        } else {
            self.amend(edit)
        }
    }

    /// Break one part of a building, a wall piece or a prop. Returns what
    /// comes down with it.
    pub(crate) fn break_part(&mut self, id: &str, part: &str) -> Result<Vec<String>, String> {
        let yards = dressing::resident(&self.snapshot());
        if dressing::is_prop(id) {
            let prop = yards.iter().find(|(name, _)| name == id);
            let (_, prop) = prop.ok_or_else(|| dressing::unknown(id))?;
            let (dropped, broken) = dressing::break_part(prop, part)?;
            self.amend(|next| {
                next.props.insert(id.into(), broken);
                Ok(())
            })?;
            return Ok(dropped);
        }
        let was = &self.sites.get(id).ok_or("unknown site")?.plan;
        let mut now = was.clone();
        let mut dropped = now.break_part(part)?;
        let yards = yards.iter().map(|(id, prop)| (id, prop));
        dropped.extend(dressing::dropped(id, [was, &now], yards));
        self.place(id.into(), now)?;
        Ok(dropped)
    }

    pub(crate) fn replacement(&self, id: &str, site: Site) -> Result<PlacedSite, String> {
        let name_error = site.level.is_some();
        self.prepare_site(id, site).map_err(|e| {
            if name_error {
                format!("site {id}: {e}")
            } else {
                e
            }
        })
    }

    pub(crate) fn prepare_site(&self, id: &str, site: Site) -> Result<PlacedSite, String> {
        validate_id(id)?;
        if self.spans.contains_key(id) {
            return Err("id already used by a span".into());
        }
        if self.roads.contains_key(id) {
            return Err("id already used by a road".into());
        }
        if let Some(level) = site.level.as_deref() {
            if site.door.is_some() && level != terrain::GROUND {
                return Err("doors on explicit site levels are not supported yet".into());
            }
            if site.door.is_none() && site.prop != Some(Prop::Boulder) {
                return Err("explicit site levels support only boulders".into());
            }
            if self.spans.is_empty() || self.terrace.is_some() || self.relief.is_some() {
                return Err(
                    "explicit site levels require dry spans without terrace or relief".into(),
                );
            }
        }
        validate_site(&site)?;
        if self.relief.as_ref().is_some_and(|field| {
            field
                .fills
                .iter()
                .any(|f| site.setback().overlaps(f.bounds()))
        }) {
            return Err("retained fill would displace a plot".into());
        }
        let placed = if self.spans.is_empty() {
            self.assemble(id, site)
        } else {
            let support = self.surface_at(site.center, site.level.as_deref());
            if support.is_err() && site.level.is_none() {
                // Ambiguous legacy centre: report plot conflicts (including
                // roads) before the span opening, as on any other plot.
                self.check_plot(id, &site)?;
            }
            let support = support?;
            let mut placed = PlacedSite::assemble(
                id,
                site,
                support.elevation as f32,
                self.relief.as_ref().map(|f| f.grid.as_ref()),
            );
            // Implicit ground is the default, including props that can
            // be refitted by a later relief edit.
            if placed.level.is_some() || support.level != terrain::GROUND {
                placed.support = Some(Arc::new(SiteSupport {
                    level: support.level.into(),
                    elevation: support.elevation,
                    cap: self.check_support(&placed, support.level)?,
                }));
            }
            placed
        };
        if placed.level.is_some() && placed.owner() == terrain::GROUND {
            self.check_door_aprons(id, &placed)?;
        }
        self.check_plot_with_model(id, &placed, Some(&placed))?;
        if placed.door.is_some() || placed.defence() {
            let building = routes::projection(placed.model.bounds);
            if self.sites.iter().any(|(key, tree)| {
                key != id && tree.high_crown && building.overlaps(tree.crown_envelope())
            }) {
                return Err("building or its attachments would intersect a tree".into());
            }
        }
        Ok(placed)
    }

    pub(crate) fn check_plot(&self, id: &str, site: &Site) -> Result<(), String> {
        self.check_plot_with_model(id, site, None)
    }

    pub(crate) fn check_plot_with_model(
        &self,
        id: &str,
        site: &Site,
        placed: Option<&PlacedSite>,
    ) -> Result<(), String> {
        let setback = site.setback();
        let crown = site.high_crown.then(|| site.crown_envelope());
        let mut crowded = None;
        for (key, other) in &self.sites {
            if key == id {
                continue;
            }
            if setback.crowds(other.setback()) {
                // Masonry may meet at joints. Keep the full padded
                // obstacles for traffic, roads and all other plots.
                if site.defence() && other.defence() && !site.parcel(0.).crowds(other.parcel(0.)) {
                    continue;
                }
                if site.level.is_some()
                    && other.level.is_some()
                    && site.level != other.level
                    && let Some(m) = placed.map(|p| &p.model)
                    && (m.bounds[1].y < other.model.bounds[0].y
                        || other.model.bounds[1].y < m.bounds[0].y)
                {
                    continue;
                }
                // Prefer the obstruction under the cursor to a neighbouring
                // setback that just happened to sort first by name.
                if other.parcel(0.).contains(site.center) {
                    crowded = Some(key);
                    break;
                }
                crowded.get_or_insert(key);
                continue;
            }
            // Always check the actual roof and attachments. A setback
            // reservation also leaves space for future sails, regardless
            // of the current eave dimension.
            if (site
                .construction
                .is_some_and(|c| c.crown_clearance == CrownClearance::Setback)
                && other.high_crown
                && setback.overlaps(other.crown_envelope()))
                || (other
                    .construction
                    .is_some_and(|c| c.crown_clearance == CrownClearance::Setback)
                    && crown.is_some_and(|c| other.setback().overlaps(c)))
            {
                return Err(format!(
                    "tree would intersect the building's kit setback at {key}"
                ));
            }
            if (other.door.is_some() || other.defence())
                && crown.is_some_and(|c| c.overlaps(routes::projection(other.model.bounds)))
            {
                return Err("tree would intersect a building or its attachments".into());
            }
        }
        if let Some(key) = crowded {
            return Err(format!("sites require 1.5 m of clearance from {key}"));
        }
        if let Some((name, road)) = self
            .roads
            .iter()
            .find(|(_, road)| placed.map_or(site.crosses(road), |s| s.bars(road)))
        {
            if site.defence() {
                if road.level() == terrain::GROUND && !road.supports_gate() {
                    return Err(format!(
                        "wall crosses road {name}, which is too wide for a gate"
                    ));
                }
                return Err(format!(
                    "wall crosses road {name}: fit a gate at a perpendicular crossing"
                ));
            }
            return Err(format!("site would overlap a road or its setback: {name}"));
        }
        if self.terrace.is_some_and(|t| t.conflicts(site)) {
            return Err("site too close to the terrace edge, stairs or landing".into());
        }
        if self.spans.values().any(|r| r.conflicts(site)) {
            return Err("site too close to a span edge, crossing or stairs".into());
        }
        if let Some(field) = &self.relief {
            if field.conflicts(site) {
                return Err("rigid plots require level ground outside the relief bands".into());
            }
            field.check_barrier(id, site)?;
        }
        // A site that cuts a race stands beside water it let in itself;
        // its replacement reshapes, and the reshape judges the footprint
        // on the ground the candidate digs.
        let reshapes = self.sites.get(id).is_some_and(PlacedSite::shapes_ground);
        if !reshapes
            && self
                .relief
                .as_ref()
                .is_some_and(|f| f.grid.wet_footprint(site.center, site.center, site.size))
        {
            return Err("site footprint would enter the river".into());
        }
        Ok(())
    }

    pub(crate) fn validate_cutaway(&self, id: Option<&str>) -> Result<(), String> {
        match id {
            Some(id) if !self.spans.contains_key(id) => {
                check_roof_lift(id, self.sites.get(id).map(|s| &s.plan))
            }
            _ => Ok(()),
        }
    }

    // The camera must already be resolved: PickCamera::ray unwraps tilt.
    // Navigation and public commands enforce different size limits, but
    // both pick in actual image coordinates without rounding to a new grid.
    pub(crate) fn pick_resolved(
        &self,
        camera: PickCamera,
        pixel: [f64; 2],
        cutaway: Option<&str>,
    ) -> Result<Reply<'_>, String> {
        self.validate_cutaway(cutaway)?;
        if !pixel
            .iter()
            .zip(camera.size)
            .all(|(&p, limit)| (0.0..f64::from(limit)).contains(&p))
        {
            return Err("pixel is outside the camera image".into());
        }
        let pixel = pixel.into();
        let (ground, ray, terrain, level) = camera.terrain(self, pixel, cutaway);
        let (site, part) = render::pick(self, ray, cutaway).unzip();
        let level = site
            .as_ref()
            .map(|id| &self.sites[id])
            .filter(|s| s.level.is_some())
            .map_or(level, PlacedSite::owner);
        Ok(Reply::Pick {
            site,
            part,
            ground: [ground.x, ground.z],
            elevation: ground.y,
            terrain,
            level: self.level_tag(level),
        })
    }

    pub fn snapshot(&self) -> Snapshot<'_> {
        self.snapshot_with(None)
    }

    pub(crate) fn snapshot_with<'a>(&'a self, closed_road: Option<&'a str>) -> Snapshot<'a> {
        #[cfg(test)]
        candidate::tests::SNAPSHOTS.set(candidate::tests::SNAPSHOTS.get() + 1);
        // Generate streets and attach doors to the unmodified layout.
        let generated_roads = routes::generate(self);
        let paths = routes::connect(self, &generated_roads);
        Snapshot {
            network: Default::default(),
            avoid_road: None,
            closed_road,
            world: self,
            stair_link: self.terrace.map(Terrace::landings),
            crossings: self
                .spans
                .keys()
                .map(|id| (id.as_str(), self.spans.links(id)))
                .collect(),
            generated_roads,
            paths,
            site_supports: self
                .sites
                .iter()
                .filter(|(_, s)| s.level.is_some())
                .filter_map(|(id, s)| Some((id.as_str(), s.support.as_deref()?)))
                .collect(),
        }
    }
}

crate::fingerprint::record!(World: environment, spans, relief, hydrology, terrace, auto_roads, roads, sites; skip props, cover, graded, streamed_decks);
crate::fingerprint::record!(PlacedSite: plan; skip model, support);

impl crate::fingerprint::Section {
    pub fn plan(world: &World) -> Self {
        Self::plan_with_sites(
            world,
            world.sites.iter().map(|(id, site)| (id, &site.plan)),
            world.environment.weather,
            world.relief.as_ref().and_then(|field| field.bench),
            &world.props,
        )
    }

    pub fn resolved_plan(plan: &crate::Plan) -> Self {
        Self::plan_with_sites(
            plan,
            plan.sites.iter(),
            plan.environment.weather,
            plan.bench,
            &plan.props,
        )
    }

    fn plan_with_sites<'a>(
        plan: &impl crate::fingerprint::Canonical,
        sites: impl Iterator<Item = (&'a String, &'a Site)>,
        weather: Option<crate::Weather>,
        bench: Option<crate::Bench>,
        props: &crate::dressing::Damage,
    ) -> Self {
        use crate::fingerprint::Canonical;
        let mut section = Self::new("plan");
        plan.feed(&mut section);
        // Length-framed pairs in site ID order. A dot cannot occur in a
        // site ID, so the framed weather label cannot start another pair.
        for (id, site) in sites {
            if let Some(level) = &site.level {
                id.feed(&mut section);
                level.feed(&mut section);
            }
            if site.turn != 0. {
                id.feed(&mut section);
                "turn.v1".feed(&mut section);
                site.turn.feed(&mut section);
            }
            if let Some(role) = site.role {
                id.feed(&mut section);
                "role.v1".feed(&mut section);
                role.id().feed(&mut section);
            }
            if site.gate_closed() {
                id.feed(&mut section);
                "gate.closed".feed(&mut section);
            }
            if !site.broken.is_empty() {
                id.feed(&mut section);
                "broken".feed(&mut section);
                site.broken.as_slice().feed(&mut section);
            }
            // The kit resolves each wheel and its race; a kit change must
            // move the plan even though the authored plan is the same.
            if let Some(rotor) = site.rotor() {
                id.feed(&mut section);
                "rotor.v1".feed(&mut section);
                rotor.feed(&mut section);
            }
        }
        for (id, broken) in props {
            id.feed(&mut section);
            "broken".feed(&mut section);
            broken.as_slice().feed(&mut section);
        }
        if let Some(weather) = weather {
            "weather.v1".feed(&mut section);
            weather.feed(&mut section);
        }
        if let Some(bench) = bench {
            bench.feed(&mut section);
        }
        section
    }
}

impl geometry::Cast {
    /// Baked regions have no spans, so streamed sweep hits omit `level`
    /// just like resident hits on a map without spans.
    pub(crate) fn sweep_region<'a>(
        self,
        grid: &terrain::Lattice,
        sites: impl Iterator<Item = (&'a String, &'a PlacedSite)>,
        mut emit: impl FnMut(f64, crate::Hit, [i32; 2]),
    ) {
        let terrain = grid.hit(self);
        let land = |_| terrain.map(|(t, part, _)| (t, part, crate::basis::GROUND));
        // A tile rank only breaks ties between pieces of the same terrain.
        let rank = terrain.map_or([0; 2], |(_, _, tile)| tile);
        Self::contacts([self], land, sites, |_, (t, id, part, _)| {
            emit(t, self.hit(t, id, part, None), rank)
        });
    }
}

/// A world with the props its layout sets out, which follow from all of it.
pub(crate) struct Standing<'w> {
    pub world: &'w World,
    props: Vec<dressing::Placed>,
}

impl Standing<'_> {
    pub fn sweep(
        &self,
        from: [f64; 3],
        to: [f64; 3],
        size: [f64; 3],
    ) -> Result<Option<crate::Hit>, String> {
        Ok(self.met(geometry::Cast::checked(from, to, size)?))
    }

    /// What keeps the rain off a place.
    pub fn shelter(&self, at: [f64; 3], drift: [f64; 2]) -> Result<Option<crate::Hit>, String> {
        if !drift.iter().all(|n| (-10.0..=10.).contains(n)) {
            return Err("rain drift must be within +/-10 m per metre of fall".into());
        }
        let rain = geometry::Cast::rain(
            geometry::point(at)?,
            glam::DVec3::new(drift[0], 0., drift[1]),
        );
        Ok(self.met(rain))
    }

    fn met(&self, cast: geometry::Cast) -> Option<crate::Hit> {
        self.first_met(cast).map(|(_, hit)| hit)
    }

    /// The first contact with the ground, a site or a prop beside one.
    pub fn first_met(&self, cast: geometry::Cast) -> Option<(f64, crate::Hit)> {
        let mut first = self.world.sweep_cast(cast);
        let props = self.props.iter().map(|(id, prop)| (id, prop));
        cast.sweep_sites(props, |time, hit| {
            let sooner = |(t, old): &(f64, crate::Hit)| {
                geometry::contact_order((time, &hit.site), (*t, &old.site)).is_lt()
            };
            if first.as_ref().is_none_or(sooner) {
                first = Some((time, hit));
            }
        });
        first
    }
}

impl World {
    /// Everything that stands here, for any number of casts.
    pub(crate) fn standing(&self) -> Standing<'_> {
        Standing {
            world: self,
            props: dressing::resident(&self.snapshot()),
        }
    }

    /// One [`Standing::sweep`]. This works out every yard, so many casts at
    /// one world share a [`World::standing`].
    pub fn sweep(
        &self,
        from: [f64; 3],
        to: [f64; 3],
        size: [f64; 3],
    ) -> Result<Option<crate::Hit>, String> {
        self.standing().sweep(from, to, size)
    }

    /// One [`Standing::shelter`].
    pub fn shelter(&self, at: [f64; 3], drift: [f64; 2]) -> Result<Option<crate::Hit>, String> {
        self.standing().shelter(at, drift)
    }

    /// Whether the rain falling now reaches a point.
    pub fn rain_sample(&self, at: [f64; 3]) -> Result<crate::RainSample, String> {
        let now = self.environment.sample();
        let raining = now.sky.rain > 0.;
        let drift = (now.wind.velocity / crate::environment::RAIN_FALL).as_dvec2();
        let cover = self.shelter(at, drift.into())?;
        Ok(crate::RainSample {
            at,
            raining,
            wet: raining && cover.is_none(),
            cover,
        })
    }
}

#[test]
fn relief_wins_an_initial_overlap_with_rock1() {
    let mut s = crate::Session::default();
    s.execute(serde_json::from_str(include_str!("../scenes/range.jsonl")).unwrap())
        .unwrap();
    let sweep = |world: &World| {
        let hit = world
            .sweep([-60.5, 0., 6.], [-60.5, 1., 6.], [3., 40., 3.])
            .unwrap()
            .unwrap();
        (hit.site, hit.part, hit.distance)
    };
    assert_eq!(
        sweep(&s.world),
        ("$terrain".into(), crate::Part::Relief, 0.)
    );
    // Keep the assembled site at the same elevation and prove it really ties.
    s.world.relief = None;
    assert_eq!(sweep(&s.world), ("rock1".into(), crate::Part::Rock, 0.));
}
