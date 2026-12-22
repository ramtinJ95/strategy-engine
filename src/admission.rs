//! The one admission rule for a defended layout. Every edit that can change
//! a defended world stages a candidate and replaces the current world only
//! through [`World::commit`], including a whole imported plan. The rule reads
//! the candidate alone, never the previous world or the order of the edits,
//! so a layout the engine accepts also reopens from its own exported plan.
//! Clock and weather presets change only the environment, which the rule
//! never reads; trials and road closures are session state.
use crate::{
    World,
    routes::{PATH_RADIUS, ROAD_RADIUS},
    spatial::Bounds,
    terrain::Field,
};
use glam::DVec2;

/// Ground that something painted or built on the land rests on: a line
/// with its half width, or an area. Resident and streamed edits judge road
/// beds against the same footings.
#[derive(Clone, Copy)]
pub(crate) enum Footing<'a> {
    Line(&'a [DVec2], f64),
    Area(Bounds),
}

impl<'a> Footing<'a> {
    pub(crate) fn road(line: &'a [DVec2]) -> Self {
        Self::Line(line, ROAD_RADIUS)
    }

    pub(crate) fn path(line: &'a [DVec2]) -> Self {
        Self::Line(line, PATH_RADIUS)
    }

    /// A rigid plot with its doorstep.
    pub(crate) fn site(site: &crate::Site) -> Self {
        Self::Area(site.parcel(2.))
    }

    /// The road whose bed moved this footing's ground.
    pub(crate) fn moved(self, field: &Field) -> Option<&str> {
        match self {
            Self::Line(line, reach) => field.moved_near(line, reach),
            Self::Area(area) => field.moved_in(area),
        }
    }
}

impl World {
    pub(crate) fn defended(&self) -> bool {
        self.sites.values().any(|site| site.defence())
    }

    /// A road bed may move this world's ground: any edit can then dig it
    /// into new ground, even one that leaves the bed itself unchanged.
    fn beds(&self) -> bool {
        self.roads.values().any(crate::Road::shapes_ground)
    }

    /// Nothing the ground layer paints or builds may stand on ground a road
    /// bed moved. The rule reads the finished candidate after every bed is
    /// dug, so whichever was placed first, the same layout is refused.
    fn check_ground(&self) -> Result<(), String> {
        let Some(field) = self.relief.as_ref().filter(|f| !f.moved.is_empty()) else {
            return Ok(());
        };
        let snapshot = self.snapshot();
        for (what, footing) in self.footings(&snapshot) {
            if let Some(bed) = footing.moved(field) {
                return Err(moved_under(bed, &what));
            }
        }
        Ok(())
    }

    /// Everything the ground layer paints or builds on this land, read from
    /// the snapshot's own lists: graded ground roads, authored or generated,
    /// door approaches, rigid plots, the bench, and every span's footprint,
    /// banks and landings. Native ribbons follow whatever ground is dug.
    fn footings<'a>(&'a self, snapshot: &'a crate::Snapshot<'a>) -> Vec<(String, Footing<'a>)> {
        let graded = |road: &crate::Road| {
            !matches!(road, crate::Road::Native { .. }) && road.level() == crate::terrain::GROUND
        };
        let mut footings: Vec<_> = self
            .roads
            .iter()
            .filter(|(_, road)| graded(road))
            .map(|(id, road)| (format!("road {id}"), Footing::road(road)))
            .collect();
        footings.extend(
            snapshot
                .generated_roads
                .iter()
                .filter(|road| graded(road))
                .map(|road| ("a generated street".to_owned(), Footing::road(road))),
        );
        footings.extend(snapshot.paths.iter().filter_map(|(id, path)| {
            let path = path.as_ref()?;
            Some((format!("the road approach to {id}"), Footing::path(path)))
        }));
        footings.extend(
            self.sites
                .iter()
                .filter(|(_, site)| site.prop.is_none())
                .map(|(id, site)| (format!("site {id}"), Footing::site(site))),
        );
        if let Some(bench) = self.relief.as_ref().and_then(|f| f.bench) {
            footings.push(("the bench".into(), Footing::Area(bench.bounds())));
        }
        for (id, span) in self.spans.iter() {
            footings.extend(
                span.base(self.spans.links(id))
                    .map(|area| (format!("span {id}"), Footing::Area(area))),
            );
        }
        footings
    }

    /// Apply an edit, staging a candidate whenever the result could be a
    /// defended layout. Plain layouts keep the in-place edit: no clone or
    /// path solves.
    pub(crate) fn stage(
        &mut self,
        may_defend: bool,
        edit: impl FnOnce(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        if !may_defend && !self.defended() && !self.beds() {
            return edit(self);
        }
        let mut next = self.clone();
        edit(&mut next)?;
        self.commit(next)
    }

    /// The single place where a candidate replaces the current world.
    /// While its generated cover is lifted the candidate is unfinished:
    /// the layer rule judges it once the cover stands again.
    pub(crate) fn commit(&mut self, next: Self) -> Result<(), String> {
        if !next.cover_lifted() {
            next.admit()?;
        }
        *self = next;
        Ok(())
    }

    /// Walls and gates may stand only where they leave every building the
    /// access it would have without them. Gate poses are traffic state, not
    /// layout, so the rule reads every opening open.
    pub(crate) fn admit(&self) -> Result<(), String> {
        use crate::network::Routing;
        self.check_ground()?;
        if !self.defended() {
            return Ok(());
        }
        for (id, site) in &self.sites {
            if site.gate() && self.roads.values().filter(|r| site.admits(r)).count() > 1 {
                return Err(format!(
                    "gate {id} spans more than one straight ground road"
                ));
            }
        }
        let mut open = self.clone();
        let mut bare = self.clone();
        for (id, placed) in &self.sites {
            if placed.defence() {
                bare.sites.remove(id);
            }
            if placed.gate_closed() {
                let mut plan = placed.plan.clone();
                plan.set_gate_closed(false);
                open.sites.insert(id.clone(), open.assemble(id, plan));
            }
        }
        // Joints may seal a circuit even when no individual panel overlaps
        // anything. A landing on an isolated road is not a substitute for
        // the access the same building has without the defences.
        let without = bare.snapshot();
        let with = open.snapshot();
        fn landing(path: &crate::Road) -> crate::RoutePoint<'_> {
            crate::RoutePoint {
                at: *path.last().expect("connected path"),
                level: path.level(),
            }
        }
        for (&id, path) in &with.paths {
            let old = without.connection(id).map(landing);
            if let Some(new) = path.as_ref().map(landing) {
                if let Some(old) = old
                    && (old.level != new.level || old.at != new.at)
                    && with.graph()?.shortest(old, new).is_none()
                {
                    return Err(format!(
                        "would cut {id} off from its road; leave an opening or fit a road gate"
                    ));
                }
                continue;
            }
            if old.is_some() || !self.sites[id].disconnected {
                return Err(format!(
                    "{id} needs a road approach; leave an opening or fit a road gate"
                ));
            }
        }
        Ok(())
    }
}

/// The one refusal for anything standing on ground a road bed moved.
pub(crate) fn moved_under(bed: &str, what: &str) -> String {
    format!("the bed of road {bed} would move the ground under {what}")
}
