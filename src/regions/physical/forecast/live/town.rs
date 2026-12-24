//! The town as it stands, for a save: every building, wall, road and closure
//! and what undoes each edit. A load puts it back and asks nobody whether it
//! would be let in today.
use super::{Arc, Header, Map, Navigation, Owners, Plot, Simulation, Store, Undo};
use crate::{Site, regions::navigation::Approach, state::state};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub(in crate::regions) struct Town {
    layout: Arc<Navigation>,
    plots: BTreeMap<String, Plot>,
    undo: VecDeque<Undo>,
    edits: usize,
    /// What the package had under the plots. Another engine may bake the
    /// same plan otherwise.
    baked: BTreeMap<String, Site>,
}

state!(Town { kept: layout, plots, undo, edits, baked; });

/// The town in its place: its layout, how far its widest plot reaches, and
/// how many edits can be undone.
pub(in crate::regions) type Stood = (Arc<Navigation>, f32, usize);

impl Town {
    pub(in crate::regions) fn of(layout: Arc<Navigation>, store: &Store) -> Result<Self, String> {
        let (plots, undo, edits) = store.edited();
        let town = Self {
            layout,
            plots,
            undo,
            edits,
            baked: store.baked_town().map_err(|e| e.to_string())?,
        };
        town.knows_parts()?;
        Ok(town)
    }

    /// Put it where the package's own town is.
    pub(in crate::regions) fn stand(
        mut self,
        sim: &mut Simulation,
        store: &mut Store,
        header: &Header,
    ) -> Result<Stood, String> {
        self.knows_parts()?;
        self.keep_place(&store.baked_town().map_err(|e| e.to_string())?);
        let Self {
            mut layout,
            mut plots,
            mut undo,
            edits,
            baked: _,
        } = self;
        let mut reach = 0f64;
        let old = (undo.iter_mut().flat_map(|edit| &mut edit.plots))
            .filter_map(|(id, plot)| Some((&*id, plot.as_mut()?)));
        for (id, plot) in plots.iter_mut().chain(old) {
            let baked = store.baked_owner(id).map_err(|e| e.to_string())?;
            *plot = std::mem::replace(plot, Plot::Vacant).fitted(id, baked);
            reach = reach.max(plot.reach());
        }
        (store.plots, store.edits) = (plots, edits);
        sim.pages.clear();
        for id in layout.paths.keys() {
            if (store.site_owner(id).map_err(|e| e.to_string())?).is_none() {
                return Err(format!("no building stands at the door of {id}"));
            }
        }
        // One layout to the next, most doorsteps are the same.
        let mut steps = BTreeMap::new();
        let revision = sim.revision;
        let layouts = undo.iter_mut().map(|edit| {
            edit.revision = revision;
            &mut edit.navigation
        });
        for nav in layouts.chain([&mut layout]) {
            let nav = Arc::get_mut(nav).expect("just read");
            nav.ground(sim, store, header, &mut steps)?;
        }
        store.undo = undo;
        Ok((layout, reach as f32, store.undo.len()))
    }

    /// Whether every part that is broken, now or after an undo, still has its
    /// name. It would stand again otherwise.
    fn knows_parts(&self) -> Result<(), String> {
        let layouts = (self.undo.iter().map(|edit| &edit.navigation)).chain([&self.layout]);
        let mut props = BTreeSet::new();
        let mut sites = BTreeMap::new();
        let mut knows = |id, site: &Site| {
            // One layout to the next, most damage is the same.
            if site.broken.is_empty() || sites.get(id) == Some(site) {
                return Ok(());
            }
            sites.insert(id, site.clone());
            (site.unknown_part(&site.broken))
                .map_or(Ok(()), |part| Err(format!("{id} has no part {part} here")))
        };
        for nav in layouts {
            for (id, site) in &nav.passages {
                knows(id, site)?;
            }
            for (id, broken) in &nav.props {
                if props.insert((id, broken)) {
                    crate::dressing::validate(id, broken)?;
                }
            }
        }
        let old = (self.undo.iter().flat_map(|edit| &edit.plots))
            .filter_map(|(id, plot)| Some((id, plot.as_ref()?)));
        for (id, plot) in self.plots.iter().chain(old) {
            if let Some(site) = plot.site() {
                knows(id, site)?;
            }
        }
        Ok(())
    }

    /// Lay the saved town over whatever this package has otherwise, also
    /// where an undo would show the package again.
    fn keep_place(&mut self, today: &BTreeMap<String, Site>) {
        let ids: BTreeSet<_> = self.baked.keys().chain(today.keys()).cloned().collect();
        for id in ids {
            let was = self.baked.get(&id);
            if was == today.get(&id) {
                continue;
            }
            let was = was.map_or(Plot::Vacant, |site| {
                Plot::standing(&id, site.clone(), None, None)
            });
            for (name, plot) in self.undo.iter_mut().flat_map(|edit| &mut edit.plots) {
                if *name == id {
                    plot.get_or_insert_with(|| was.clone());
                }
            }
            self.plots.entry(id).or_insert(was);
        }
    }
}

/// Doorsteps that were made already, by their building.
type Steps = BTreeMap<String, (Option<crate::Road>, Line, Arc<Approach>)>;
type Line = (glam::DVec2, glam::DVec2);

impl Navigation {
    /// Make what a save leaves to the ground: that with this layout's decks
    /// on it, and the doorsteps.
    fn ground(
        &mut self,
        sim: &mut Simulation,
        store: &Store,
        header: &Header,
        made: &mut Steps,
    ) -> Result<(), String> {
        let revision = sim.revision;
        let ground = if self.laid.decks == sim.laid.decks {
            sim.laid.ground.clone()
        } else {
            let mut map = Map::new(sim, store, self, revision, Owners([0; 64]));
            let mut ground = (*map.land(header)?).clone();
            ground.decks = self.laid.decks.clone();
            Some(Arc::new(ground))
        };
        Arc::get_mut(&mut self.laid).expect("just read").ground = ground;
        let mut map = Map::new(sim, store, self, revision, Owners([0; 64]));
        for (id, door) in &self.paths {
            let Some(base) = door.approach.as_ref().map(|a| &a.base) else {
                continue;
            };
            let same = made.get(id);
            if same.is_none_or(|(road, line, old)| {
                (road, *line, &old.base) != (&door.road, door.line, base)
            }) {
                let steps = map.steps(base.clone(), door.line, door.road.as_deref())?;
                made.insert(id.clone(), (door.road.clone(), door.line, Arc::new(steps)));
            }
        }
        for (id, door) in &mut self.paths {
            if door.approach.is_some() {
                door.approach = Some(made[id].2.clone());
            }
        }
        Ok(())
    }
}
