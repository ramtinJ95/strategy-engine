//! What a rule can see of the valley, and the hearing that it is given. It
//! runs on the region worker, where the land is: a search for a way reads
//! that, and takes too long for a frame.
use super::{Given, Map, Navigation, Prepared, Stage, carrier_order};
use crate::{
    At, Kind, PersonId, Trial,
    motion::End,
    people::People,
    regions::{Action, Cache},
    routes,
    script::{Giver, News, Slot},
    traffic::{
        Traffic,
        walk::{Place, Ways},
    },
};
use glam::{DVec2, Vec3Swizzles};
use std::cell::RefCell;

/// The valley on the tick of an event, as every question of a script sees
/// it. Nothing here changes any of it: an order is tried on a copy of the
/// delivery, and what a script asks is answered as things stood before it.
///
/// A question that only looks reads the fields. One about the land is a
/// method that borrows `land` for as long as it takes.
pub(crate) struct Valley<'a> {
    pub traffic: Traffic,
    pub people: &'a People,
    nav: &'a Navigation,
    /// None where a script is only tried before it is applied.
    land: Option<RefCell<Map<'a>>>,
}

/// What someone is about, as their card says it.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Doing {
    /// They have no part in the delivery.
    Home,
    /// Indoors with nothing to carry or make.
    Idle,
    /// Out with the crew without a load, or making something.
    Working,
    Carrying,
    /// Out alone, or about to be.
    Walking,
    /// Where they were sent.
    Waiting,
    /// No way led on to where they were sent.
    Stopped,
}

pub(crate) struct Found {
    pub at: At,
    /// Where that is on the map.
    pub point: DVec2,
    pub doing: Doing,
    /// Whether they were taken off the job.
    pub off: bool,
    /// The building they were sent to.
    pub to: Option<String>,
    pub fallen: bool,
}

/// The delivery after a rule heard the news of a tick, and what it ordered.
pub(in crate::regions) struct Heard {
    pub prepared: Prepared,
    pub slot: Slot,
    pub orders: Vec<(Action, Giver)>,
}

#[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
impl<'a> Valley<'a> {
    /// One to try a script on, without the land.
    pub fn imagined(traffic: Traffic, people: &'a People, nav: &'a Navigation) -> Self {
        Self {
            traffic,
            people,
            nav,
            land: None,
        }
    }

    pub fn whereabouts(&self, id: &PersonId) -> Result<Found, String> {
        let t = &self.traffic;
        let person = (self.people.get(id)).ok_or_else(|| format!("nobody here is {id}"))?;
        let seat = t.seat(id);
        let at = Cache::listed(id, person, seat.map(|seat| (t, seat)))?.at;
        let point = match &at {
            At::Ground(p) => (*p).into(),
            At::Site(site) => (self.nav.paths.get(site)).map_or(DVec2::ZERO, |door| door.center),
        };
        let agent = seat.map(|seat| &t.agents[seat]);
        let sent = agent.and_then(|a| a.walk.as_ref()?.to.as_ref());
        Ok(Found {
            at,
            point,
            doing: match seat {
                Some(seat) => t.doing(seat)?,
                None => Doing::Home,
            },
            // Whoever is on no crew has no job to be off.
            off: agent.is_some_and(|a| a.off && a.lane.is_some()),
            to: match sent {
                Some(Place::Site(site)) => Some(site.clone()),
                _ => None,
            },
            fallen: person.fallen(),
        })
    }

    /// How far someone would walk to a place, from where they are now or from
    /// the door of a building, by the search that shows the player the way
    /// before a click. Or why they would not get there. From a building it is
    /// the way of the kind that lives in them.
    pub fn way(&self, from: &str, to: &Place) -> Result<Result<f64, String>, String> {
        // Whoever has no seat has everyone in their way.
        let nobody = self.traffic.agents.len();
        let (kind, start, seat) = match from.parse::<PersonId>() {
            Ok(id) => {
                let person =
                    (self.people.get(&id)).ok_or_else(|| format!("nobody here is {id}"))?;
                match self.traffic.seat(&id) {
                    Some(seat) => (person.kind, self.leaves(seat)?, seat),
                    None => {
                        let work = person.work.as_ref().map(|job| &job.site);
                        let start = match (person.home.as_ref().or(work), &person.out) {
                            (Some(site), _) => End::Door(site.clone()),
                            (None, out) => out.as_ref().expect("someone who is here").at.clone(),
                        };
                        (person.kind, start, nobody)
                    }
                }
            }
            Err(_) if self.nav.stands(from) => (Kind::default(), End::Door(from.into()), nobody),
            Err(_) => return Err(format!("{from} is neither a person nor a building here")),
        };
        let Some(land) = &self.land else {
            return Ok(Err("No way is looked for while a script is tried".into()));
        };
        let mut map = land.borrow_mut();
        // A question leaves no trace: the delivery does not depend on what
        // was looked at.
        let owners = map.owners.clone();
        map.cost = Default::default();
        let far = (map.stop(kind, to, &self.traffic.claims(seat))).and_then(|goal| {
            if goal == start {
                return Ok(0.);
            }
            let way = (self.traffic).way_of(kind, seat, [&start, &goal], &mut *map)?;
            Ok(way.metres())
        });
        map.owners = owners;
        Ok(far)
    }

    /// Where someone would set out from now.
    fn leaves(&self, seat: usize) -> Result<End, String> {
        let t = &self.traffic;
        if let Some(end) = t.sets_out_from(seat) {
            return Ok(end);
        }
        let Some(at) = t.agents[seat].position.map(|p| p.xz()) else {
            return Ok(End::Door(t.inside(seat)?.into()));
        };
        // On the road with the crew, or still on the path of a door.
        let r = t.resident(seat)?;
        let door = [r.from, r.to].into_iter().flatten().find(|id| {
            let path = (self.nav.paths.get(*id)).and_then(|door| door.road.as_ref());
            path.is_some_and(|path| {
                routes::closest(at, path).distance(at) < 1e-3
                    && path
                        .last()
                        .is_some_and(|landing| landing.distance(at) > 1e-3)
            })
        });
        Ok(door.map_or(End::Here(at), |id| End::Door(id.into())))
    }

    /// Take an order on a copy of the delivery, by the handler that takes the
    /// player's, and refuse it for the same reasons.
    pub fn take(&self, copy: &mut Traffic, order: &Action) -> Result<(), String> {
        match order {
            Action::Reorder { request, units } => copy.reorder(*request, *units),
            Action::SetNeed {
                site,
                good,
                schedule,
            } => copy.set_need(site, good, *schedule, &|id| self.nav.stands(id)),
            Action::Duty { .. } | Action::Send { .. } => match &self.land {
                Some(land) => {
                    let mut map = land.borrow_mut();
                    map.cost = Default::default();
                    carrier_order(copy, &mut map, order).map(|_: Given| ())
                }
                None => Ok(()),
            },
            _ => unreachable!("no script can order this"),
        }
    }
}

/// Tell the rule everything the last tick brought, in order. What it orders
/// on one piece of news is done before it hears the next.
pub(super) fn hear(
    news: &[News],
    mut slot: Slot,
    prepared: Prepared,
    people: &People,
    stage: &Stage<'_>,
    mut map: Map<'_>,
) -> Result<Heard, String> {
    let Trial::Traffic(traffic) = prepared.trial else {
        return Err("start a supply trial first".into());
    };
    if map.sim.revision != stage.revision {
        return Err("stale physical read".into());
    }
    map.owners = (*prepared.owners).clone();
    let mut valley = Valley {
        traffic,
        people,
        nav: stage.nav,
        land: Some(map.into()),
    };
    let mut orders = Vec::new();
    for (n, news) in news.iter().enumerate() {
        if let Some((given, by)) = slot.hear(&mut valley, news, n == 0)? {
            orders.extend(given.into_iter().map(|order| (order, by.clone())));
        }
    }
    let land = valley.land.expect("the land").into_inner();
    Ok(Heard {
        prepared: Prepared {
            trial: Trial::Traffic(valley.traffic),
            owners: land.owners.into(),
            hired: None,
            since: None,
        },
        slot,
        orders,
    })
}
