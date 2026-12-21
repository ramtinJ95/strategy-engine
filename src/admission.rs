//! The one admission rule for a defended layout. Every edit that can change
//! a defended world stages a candidate and replaces the current world only
//! through [`World::commit`], including a whole imported plan. The rule reads
//! the candidate alone, never the previous world or the order of the edits,
//! so a layout the engine accepts also reopens from its own exported plan.
//! Clock and weather presets change only the environment, which the rule
//! never reads; trials and road closures are session state.
use crate::World;
use crate::terrain::Mover;

impl World {
    pub(crate) fn defended(&self) -> bool {
        self.sites.values().any(|site| site.defence())
    }

    /// Road beds have moved some of this world's ground.
    fn dug(&self) -> bool {
        self.relief.as_ref().is_some_and(|f| !f.moved.is_empty())
    }

    /// Nothing may stand on ground a road bed or race moved: a graded
    /// ground road, a rigid plot with its doorstep, the bench, or a
    /// building's road approach. The rule reads the finished candidate after every bed is
    /// dug, so whichever was placed first, the same layout is refused.
    fn check_ground(&self) -> Result<(), String> {
        use crate::routes::{PATH_RADIUS, ROAD_RADIUS};
        let Some(field) = self.relief.as_ref().filter(|_| self.dug()) else {
            return Ok(());
        };
        let refuse = |bed: &Mover, what: String| Err(moved_under(bed, &what));
        for (id, road) in &self.roads {
            if !matches!(road, crate::Road::Native { .. })
                && road.level() == crate::terrain::GROUND
                && let Some(bed) = field.moved_near(road, ROAD_RADIUS)
            {
                return refuse(bed, format!("road {id}"));
            }
        }
        for (id, site) in &self.sites {
            if site.prop.is_none()
                // A site's own race may run beside it, never under its walls.
                && let Some(bed) = (field.moved_in(site.parcel(2.), |by| by.race_of(id)))
                    .or_else(|| field.moved_in(site.parcel(0.), |_| false))
            {
                return refuse(bed, format!("site {id}"));
            }
        }
        // A race may cut the bench beside what stands on it, all judged
        // above; a road bed may not regrade it.
        let race = |by: &Mover| matches!(by, Mover::Race(_));
        if let Some(bed) = field.bench.and_then(|b| field.moved_in(b.bounds(), race)) {
            return refuse(bed, "the bench".into());
        }
        for (id, path) in &self.snapshot().paths {
            if let Some(bed) = path.as_ref().and_then(|p| field.moved_near(p, PATH_RADIUS)) {
                return refuse(bed, format!("the road approach to {id}"));
            }
        }
        Ok(())
    }

    /// Apply an edit, staging a candidate whenever the result could be a
    /// defended layout. Plain layouts keep the in-place edit: no clone or
    /// path solves.
    pub(crate) fn stage(
        &mut self,
        may_defend: bool,
        edit: impl FnOnce(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        if !may_defend && !self.defended() && !self.dug() {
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
pub(crate) fn moved_under(bed: &Mover, what: &str) -> String {
    format!("{bed} would move the ground under {what}")
}
