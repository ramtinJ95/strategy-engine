//! What a rule can see of the valley, and the hearing that it is given. It
//! runs on the region worker, where the land is: a search for a way reads
//! that, and takes too long for a frame.
use super::{Given, Hearing, Map, NOBODY, Navigation, Prepared, Stage, carrier_order};
use crate::{
    At, Kind, PersonId, Trial,
    harm::Condition,
    motion::End,
    people::People,
    regions::{
        Action, Cache, Key, Viewer, check_point,
        harm::Part,
        physical::{Simulation, Store},
        sight::{self, Asked, Ground, Question},
    },
    routes,
    script::{Giver, Slot, Tellers},
    sight::{Eye, Look, Stands, Tile},
    sightings::{Around, Book, Moment, Sighting, Untold},
    traffic::{
        Traffic,
        group::Refused,
        walk::{Place, Ways},
    },
};
use glam::{DVec2, Vec3Swizzles};
use std::{cell::RefCell, collections::BTreeMap, sync::Arc};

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
    /// Metres across.
    side: i32,
    now: Moment,
    /// What it was told of by now, and what people carry.
    book: &'a Book,
    /// By the orders up to here.
    tellers: Tellers,
    /// What is left of every part that was hit.
    harm: BTreeMap<Part, Condition>,
    /// None where a script is only tried before it is applied.
    land: Option<RefCell<Map<'a>>>,
    /// The layout and the air on this tick, for whoever looks.
    asked: Option<&'a Asked>,
}

/// The ground as the region worker reads it for itself.
struct Here<'m, 'a>(&'m mut Map<'a>);

impl Ground for Here<'_, '_> {
    fn tile(&mut self, key: Key, asked: &Asked) -> Result<Arc<Tile>, String> {
        let (sim, store): (&mut Simulation, &Store) = (self.0.sim, self.0.store);
        sim.tile(store, &asked.layout, asked.revision, key)
    }

    fn tower(&mut self, id: &str, revision: i64) -> Result<Option<(DVec2, DVec2)>, String> {
        self.0.sim.tower(self.0.store, id, revision)
    }
}

/// What someone is about, as their card says it.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Doing {
    /// They have no part in the delivery.
    Home,
    /// Indoors with nothing to carry or make.
    Idle,
    /// Out with the crew without a load, or making or building something.
    Working,
    Carrying,
    /// Out alone, or about to be.
    Walking,
    /// Where they were sent.
    Waiting,
    /// No way led on to where they were sent.
    Stopped,
}

/// What someone sees.
#[derive(Default)]
pub(crate) struct Seen {
    pub people: Vec<crate::Listed>,
    /// Of the point asked about.
    pub point: Option<crate::sight::Sighting>,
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
    /// Who gave them their last order, if anyone did.
    pub told_by: Option<String>,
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
    pub fn imagined(
        traffic: Traffic,
        people: &'a People,
        nav: &'a Navigation,
        side: i32,
        book: &'a Book,
    ) -> Self {
        Self {
            traffic,
            people,
            nav,
            side,
            now: Moment::default(),
            book,
            tellers: Tellers::new(),
            harm: BTreeMap::new(),
            land: None,
            asked: None,
        }
    }

    /// Whom the valley was told of, newest first, as the player's map has
    /// them.
    pub fn sightings(&self) -> Result<Vec<Sighting>, String> {
        (self.book.known).list(self.now, |id| self.people.called(id))
    }

    /// What someone has yet to tell, as their card says it.
    pub fn untold(&self, id: &PersonId) -> Result<Option<Untold>, String> {
        (self.people.get(id)).ok_or_else(|| format!("nobody here is {id}"))?;
        (self.book).untold(id, self.now, |id| self.people.called(id))
    }

    /// What the valley was told of the ground within so many metres.
    pub fn around(&self, at: DVec2, metres: f64) -> Result<Around, String> {
        check_point(self.side, at)?;
        if !(metres >= 0. && metres.is_finite()) {
            return Err(format!("{metres} is no distance"));
        }
        let blank = self.book.blank(self.side);
        let called = |id: &PersonId| self.people.called(id);
        (self.book.known).around(at, metres, &blank, self.now, called)
    }

    /// Whom a person or a tower sees on this tick, and how one point looks to
    /// them. It is the answer to the player's question, with the ground read
    /// here: nothing in it depends on when it is asked or what was loaded.
    /// Nobody sees anything while a script is tried. Whoever does not tell the
    /// valley what they see does not tell a rule either, nor by that where
    /// they are.
    pub fn sight(&self, viewer: &str, at: Option<DVec2>) -> Result<Seen, String> {
        let viewer = Viewer::named(viewer);
        if let Viewer::Person(id) = &viewer
            && let Some(person) = self.people.get(id)
            && !person.kind.tells()
        {
            return Err(format!("{id} does not tell the valley what they see"));
        }
        // Nor does anybody who has fallen see a thing.
        if let Viewer::Person(id) = &viewer
            && self.people.get(id).is_some_and(|p| p.fallen())
        {
            return Ok(Seen::default());
        }
        let missing = viewer.missing();
        let (Some(land), Some(asked)) = (&self.land, self.asked) else {
            return Ok(Seen::default());
        };
        let census = Cache::census(self.people, Some(&self.traffic))?;
        let mut everyone = census.clone();
        let at = at.map(|at| (at, None));
        let question = Question::new(viewer, census, at, self.side, asked.clone())?;
        let question = question.ok_or_else(|| missing.clone())?;
        let mut stands = Stands::new(self.side);
        let eye: Eye = sight::eye(&question, &mut stands, &mut Here(&mut land.borrow_mut()))?
            .ok_or(missing)?;
        let looks = question.people(&stands, &eye);
        everyone.retain(|p| looks.get(&p.id) == Some(&Look::Seen));
        Ok(Seen {
            people: everyone,
            point: question.point(&stands, &eye),
        })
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
            off: seat.is_some_and(|seat| t.off_work(seat)),
            told_by: self.tellers.get(id).cloned(),
            to: match sent {
                Some(Place::Site(site)) => Some(site.clone()),
                _ => None,
            },
            fallen: person.fallen(),
        })
    }

    /// What is left of a part of a site. None if it does not stand.
    pub fn part(&self, site: &str, part: &str) -> Result<Option<Condition>, String> {
        let Some(land) = &self.land else {
            return Ok(None);
        };
        let mut map = land.borrow_mut();
        let owners = map.owners.clone();
        map.afresh();
        let takes = map.takes(site, part);
        map.owners = owners;
        Ok(takes?.map(|takes| {
            let hit = self.harm.get(&(site.to_owned(), part.to_owned()));
            hit.copied().unwrap_or_else(|| Condition::after(0, takes))
        }))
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
        map.afresh();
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
    /// player's, and refuse it for the same reasons. A group order that
    /// somebody cannot follow leaves the copy as it was, and they are the
    /// answer.
    pub fn take(&self, copy: &mut Traffic, order: &Action) -> Result<Vec<Refused>, String> {
        match order {
            Action::Reorder { request, units } => copy.reorder(*request, *units)?,
            Action::SetNeed {
                site,
                good,
                schedule,
            } => copy.set_need(site, good, *schedule, &|id| self.nav.stands(id))?,
            Action::Duty { .. }
            | Action::Send { .. }
            | Action::Strike { .. }
            | Action::TakeLoad { .. } => {
                if let Some(land) = &self.land {
                    let mut map = land.borrow_mut();
                    map.afresh();
                    let _: Given = carrier_order(copy, &mut map, order)?;
                }
            }
            Action::Group { people, order } => {
                if people.is_empty() {
                    return Err(NOBODY.into());
                }
                if let Some(land) = &self.land {
                    let mut map = land.borrow_mut();
                    map.afresh();
                    let owners = map.owners.clone();
                    let mut tried = copy.clone();
                    if let Err(mut cannot) = tried.order_group(people, order, &mut *map) {
                        map.owners = owners;
                        // A script can name anybody.
                        for one in &mut cannot {
                            if self.people.get(&one.resident).is_none() {
                                one.why = "There is no such person".into();
                            }
                        }
                        return Ok(cannot);
                    }
                    *copy = tried;
                }
            }
            _ => unreachable!("no script can order this"),
        }
        Ok(Vec::new())
    }
}

/// Tell the rule everything the last tick brought, in order. What it orders
/// on one piece of news is done before it hears the next.
pub(super) fn hear(hearing: Hearing, stage: &Stage<'_>, mut map: Map<'_>) -> Result<Heard, String> {
    let Hearing {
        news,
        mut slot,
        prepared,
        people,
        now,
        book,
        tellers,
        harm,
        asked,
    } = hearing;
    let Trial::Traffic(traffic) = prepared.trial else {
        return Err("start a supply trial first".into());
    };
    if map.sim.revision != stage.revision {
        return Err("stale physical read".into());
    }
    map.owners = (*prepared.owners).clone();
    let mut valley = Valley {
        traffic,
        people: &people,
        nav: stage.nav,
        side: map.sim.side,
        now,
        book: &book,
        tellers,
        harm,
        land: Some(map.into()),
        asked: Some(&asked),
    };
    let mut orders = Vec::new();
    for (n, news) in news.iter().enumerate() {
        if let Some((given, by)) = slot.hear(&mut valley, news, n == 0)? {
            for who in given.iter().flat_map(Action::told) {
                valley.tellers.insert(who.clone(), by.script.clone());
            }
            orders.extend(given.into_iter().map(|order| (order, by.clone())));
        }
    }
    let land = valley.land.expect("the land").into_inner();
    Ok(Heard {
        prepared: Prepared {
            trial: Trial::Traffic(valley.traffic),
            owners: land.owners.into(),
            hired: None,
            must: false,
        },
        slot,
        orders,
    })
}
