//! The one admission rule for a defended or decked layout. Every edit that
//! can change such a world stages a candidate and replaces the current world only
//! through [`World::commit`], including a whole imported plan. The rule reads
//! the candidate alone, never the previous world or the order of the edits,
//! so a layout the engine accepts also reopens from its own exported plan.
//! Clock and weather presets change only the environment, which the rule
//! never reads; trials and road closures are session state.
use crate::{
    World,
    routes::PATH_RADIUS,
    spatial::Rect,
    terrain::{Field, Mover},
};
use glam::DVec2;

/// Ground that something painted or built on the land rests on: a line
/// with its half width, or an area and the races that may cut it. Resident
/// and streamed edits judge beds and races against the same footings.
#[derive(Clone, Copy)]
pub(crate) enum Footing<'a> {
    Line(&'a [DVec2], f64),
    Area(Rect, Cut<'a>),
}

/// Which races may cut an area's ground: no bed may.
#[derive(Clone, Copy)]
pub(crate) enum Cut<'a> {
    None,
    /// Only this site's own race, beside its walls.
    Own(&'a str),
    /// Any race.
    Races,
}

impl<'a> Footing<'a> {
    pub(crate) fn road(road: &'a crate::Road) -> Self {
        Self::Line(road, road.radius())
    }

    pub(crate) fn path(line: &'a [DVec2]) -> Self {
        Self::Line(line, PATH_RADIUS)
    }

    pub(crate) fn area(area: impl Into<Rect>) -> Self {
        Self::Area(area.into(), Cut::None)
    }

    /// A rigid plot with its doorstep: its own race may run beside it,
    /// never under its walls.
    pub(crate) fn site(id: &'a str, site: &crate::Site) -> [Self; 2] {
        [
            Self::Area(site.parcel(0.), Cut::None),
            Self::Area(site.parcel(2.), Cut::Own(id)),
        ]
    }

    /// The bed or race that moved this footing's ground.
    pub(crate) fn moved(self, field: &Field) -> Option<&Mover> {
        match self {
            Self::Line(line, reach) => field.moved_near(line, reach),
            Self::Area(area, cut) => field.moved_in(area, |by| match cut {
                Cut::None => false,
                Cut::Own(id) => by.race_of(id),
                Cut::Races => matches!(by, Mover::Race(_)),
            }),
        }
    }
}

impl crate::Snapshot<'_> {
    /// Every leg routing will hand to motion, with the ribbon it runs on:
    /// road legs split at their junctions, then every door approach, which
    /// is never a ribbon leg.
    pub(crate) fn walked_legs(&self) -> Result<Vec<WalkedLeg>, String> {
        walked_legs(self, self.paths.values().flatten())
    }

    /// The same legs of a decked world, each with its widest body.
    pub(crate) fn walked_bodies(&self) -> Vec<([DVec2; 2], f64)> {
        let widest = |ribbon| crate::traffic::bodies(ribbon).fold(0., f64::max);
        (self.walked_legs())
            .expect("a decked world was admitted with its graph")
            .into_iter()
            .map(|(leg, ribbon)| (leg, widest(ribbon)))
            .collect()
    }
}

pub(crate) type WalkedLeg = ([DVec2; 2], crate::routes::Ribbon);

/// The same for any layout, resident or streamed.
pub(crate) fn walked_legs<'a, 'p>(
    layout: &impl crate::network::Routing<'a>,
    paths: impl Iterator<Item = &'p crate::Road>,
) -> Result<Vec<WalkedLeg>, String> {
    let roads = (layout.graph()?.legs()).map(|[a, b]| {
        let (a, b) = (a.at, b.at);
        ([a, b], layout.ribbon(a, b))
    });
    let paths = paths.flat_map(|path| {
        path.windows(2)
            .map(|w| ([w[0], w[1]], crate::routes::Ribbon::Graded))
    });
    Ok(roads.chain(paths).filter(|([a, b], _)| a != b).collect())
}

impl World {
    pub(crate) fn defended(&self) -> bool {
        self.sites.values().any(|site| site.defence())
    }

    /// A road bed or race may move this world's ground: any edit can then
    /// dig it into new ground, even one that leaves the bed itself unchanged.
    fn beds(&self) -> bool {
        self.roads.values().any(crate::Road::shapes_ground)
            || self.sites.values().any(crate::PlacedSite::shapes_ground)
    }

    /// Nothing the ground layer paints or builds may stand on ground a road
    /// bed or race moved. The rule reads the finished candidate after every bed is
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

    /// Every leg routing will hand to motion, road legs split at their
    /// junctions and every door approach, must pass motion's own walking
    /// rule against the decks, for every body traffic sends along it. A
    /// junction or approach one of them could not take is refused here, by
    /// whichever command made it.
    fn check_decks(&self) -> Result<(), String> {
        match self.relief.as_ref() {
            Some(field) => {
                self.check_carried(&field.decks)?;
                field.check_walks(self.snapshot().walked_legs()?)
            }
            None => Ok(()),
        }
    }

    /// No wall or gate may stand where one of these decks lies, whichever
    /// was built first.
    pub(crate) fn check_carried(&self, decks: &[crate::terrain::Deck]) -> Result<(), String> {
        (self.sites.iter().filter(|(_, site)| site.defence()))
            .try_for_each(|(id, site)| crate::terrain::stands_clear(id, site, &[], decks))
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
        for (id, site) in self.sites.iter().filter(|(_, site)| site.prop.is_none()) {
            footings.extend(Footing::site(id, site).map(|f| (format!("site {id}"), f)));
        }
        // A race may cut the bench beside what stands on it, all judged
        // above; a road bed may not regrade it.
        for bench in self
            .relief
            .as_ref()
            .and_then(|f| f.bench)
            .into_iter()
            .flat_map(crate::Bench::parcels)
        {
            footings.push((
                "the bench".into(),
                Footing::Area(bench.bounds().into(), Cut::Races),
            ));
        }
        for (id, span) in self.spans.iter() {
            footings.extend(
                span.base(self.spans.links(id))
                    .map(|area| (format!("span {id}"), Footing::area(area))),
            );
        }
        footings
    }

    /// Apply an edit in place while the layout is plain: no clone or path
    /// solves. A layout with defences, beds or decks stages it instead.
    pub(crate) fn amend(
        &mut self,
        edit: impl FnOnce(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        if !self.defended() && !self.beds() && !self.decked() {
            return edit(self);
        }
        self.stage(edit)
    }

    /// Apply an edit to a staged candidate and admit it before it replaces
    /// this world, so a refusal leaves the world untouched.
    pub(crate) fn stage(
        &mut self,
        edit: impl FnOnce(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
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
            // Removing the last deck can strand what rode it too.
            if self.decked() || next.decked() {
                next.check_decks()?;
            }
        }
        *self = next;
        Ok(())
    }

    /// Walls, gates and decks may stand only where they leave every
    /// building the access it would have without them. Gate poses are
    /// traffic state, not layout, so the rule reads every opening open.
    pub(crate) fn admit(&self) -> Result<(), String> {
        use crate::network::Routing;
        self.check_ground()?;
        if !self.defended() && !self.decked() {
            return Ok(());
        }
        let remedy = match (self.defended(), self.decked()) {
            (true, false) => "leave an opening or fit a road gate",
            (false, _) => "keep decks clear of its door",
            (true, true) => "leave an opening, fit a road gate or keep decks clear of its door",
        };
        let mut open = self.clone();
        let mut bare = self.clone();
        if let Some(field) = bare.relief.as_mut() {
            field.decks = Default::default();
        }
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
                    return Err(format!("would cut {id} off from its road; {remedy}"));
                }
                continue;
            }
            if old.is_some() || !self.sites[id].disconnected {
                return Err(format!("{id} needs a road approach; {remedy}"));
            }
        }
        Ok(())
    }
}

/// The one refusal for anything standing on ground a road bed moved.
pub(crate) fn moved_under(bed: &Mover, what: &str) -> String {
    format!("{bed} would move the ground under {what}")
}
