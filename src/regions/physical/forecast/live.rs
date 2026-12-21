//! The viewer owns an immutable package revision. Prepare both sets of
//! physical legs on its storage worker so changing admission is a tick
//! boundary edit, never a wait for cold pages or an asynchronous rewind.
use super::{Cost, Map, Navigation, Owners, Prepared, Profiles, Request, Simulation, Store};
use crate::{
    Command, Road, Session, Trial,
    motion::Reads,
    traffic::{Leg, SupplyMap, SupplyPlan},
};
use glam::DVec2;
use std::sync::Arc;

pub(in crate::regions) struct Dispatch {
    pub prepared: Prepared,
    pub bypass: Result<Bypass, String>,
}

pub(in crate::regions) struct Bypass {
    pub road: Road,
    // At most one pair per directed profile (including unloaded returns).
    legs: Vec<[Arc<Leg>; 2]>,
}

impl Bypass {
    pub fn resolve(&self, leg: &Leg, closed: bool) -> Result<Arc<Leg>, String> {
        self.legs
            .iter()
            .find(|pair| pair[0].endpoints() == leg.endpoints())
            .map(|pair| pair[usize::from(closed)].clone())
            .ok_or_else(|| "no prepared route for this trip".into())
    }
}

impl Map<'_> {
    // The pinned Highlands pass is the only road. Join the two landings
    // around its central stretch. The shared ends leave every approach
    // unchanged and the straight pass remains shortest while it is open.
    fn bypass(&mut self) -> Result<Navigation, String> {
        let points = vec![
            [0., -6.],
            [0., -3.5],
            [-3.4, -1.2],
            [-3.4, 1.2],
            [0., 3.5],
            [0., 6.],
        ];
        // The entire stroke is inside the flat strip. Only the four
        // adjoining regions can own a site within its setback. Use the
        // resident road editor on those actual sites, including saved edits.
        let mut edit = Session::default();
        for x in [-1., 1.] {
            for z in [-1., 1.] {
                let key = crate::regions::owner(self.sim.side, DVec2::new(x, z));
                let sites = &self.page(key)?.sites;
                edit.world.sites.extend(
                    sites
                        .iter()
                        .filter(|(_, s)| s.center.abs().max_element() <= 12.)
                        .cloned(),
                );
            }
        }
        edit.execute(Command::Road {
            id: "bypass".into(),
            level: None,
            points,
        })?;
        let road = edit.world.roads.remove("bypass").unwrap();
        for pair in road.windows(2) {
            if (&mut *self).wet(
                pair[0],
                pair[1],
                DVec2::splat(2. * crate::routes::ROAD_RADIUS),
            )? {
                return Err("bypass would cross water".into());
            }
        }
        self.nav.with_bypass_only(road).map_err(|e| e.to_string())
    }
}

pub(in crate::regions) fn dispatch(
    plan: SupplyPlan,
    sim: &mut Simulation,
    store: &Store,
    nav: &Navigation,
    revision: i64,
    closed: bool,
) -> Result<Dispatch, String> {
    let mut map = Map {
        sim,
        store,
        nav,
        revision,
        owners: Owners([0; 64]),
        cost: Cost::default(),
    };
    let detour = map.bypass();
    if closed {
        map.nav = detour.as_ref().map_err(Clone::clone)?;
    }
    let trial = Request::Supply(plan).compile(&mut map)?;
    let Trial::Traffic(t) = &trial else {
        unreachable!()
    };
    // A bad bypass must not prevent a delivery on the unmodified pass.
    let bypass = detour
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|alternative| {
            map.nav = if closed { nav } else { alternative };
            let mut profiles = Profiles::new(&mut map);
            let mut legs = Vec::new();
            for original in t.supply_legs() {
                let (from, to, width) = original.endpoints();
                let other = profiles.leg(from, to, width)?;
                legs.push(if closed {
                    [other, original.clone()]
                } else {
                    [original.clone(), other]
                });
            }
            Ok(Bypass {
                road: alternative.inputs.roads[0].clone(),
                legs,
            })
        });
    let prepared = Prepared {
        trial,
        owners: map.owners.into(),
    };
    Ok(Dispatch { prepared, bypass })
}
