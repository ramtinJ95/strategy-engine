//! What a rule can see of the valley, and the hearing that it is given. It
//! runs on the region worker, where the land is: a search for a way reads
//! that, and takes too long for a frame.
use super::{
    Closure, Given, Hearing, Map, NOBODY, Navigation, Prepared, Stage, build, carrier_order,
    closure,
};
use crate::{
    At, Kind, PersonId, Trial,
    harm::Condition,
    motion::End,
    people::People,
    regions::{
        Action, Cache, Key, Viewer, check_point,
        harm::Part,
        physical::{Owners, Simulation, Store, forecast::Closed},
        sight::{self, Asked, Ground, Question},
        storage::Header,
    },
    routes,
    script::{Giver, Slot, Tellers, Turned},
    sight::{Eye, Look, Stands, Tile},
    sightings::{Around, Book, Moment, Sighting, Untold},
    traffic::{
        Traffic,
        build::{Build, Job},
        employ::Opening,
        group::Refused,
        walk::{Place, Ways},
    },
};
use glam::{DVec2, Vec3Swizzles};
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::BTreeMap,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    sync::Arc,
};

/// The valley on the tick of an event, as every question of a script sees
/// it. Nothing here changes any of it: an order is tried on a copy of the
/// delivery, and what a script asks is answered as things stood before it.
///
/// A question that only looks reads the fields. One about the land is a
/// method that borrows `land` for as long as it takes.
pub(crate) struct Valley<'a> {
    pub traffic: Traffic,
    /// Who is here, with the work that was given to them up to here.
    pub people: Cow<'a, People>,
    nav: Arc<Navigation>,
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
    land: Option<RefCell<Land<'a>>>,
    /// The layout and the air on this tick, for whoever looks.
    asked: Option<Asked>,
}

/// The land on the region worker, with every closure of this hearing so far
/// in its store. They are taken out again at the end: the session puts them
/// there once it takes the orders.
struct Land<'a> {
    sim: &'a mut Simulation,
    store: &'a mut Store,
    header: &'a Header,
    revision: i64,
    owners: Owners,
    /// In the order they were given.
    closures: Vec<Closure>,
}

impl Land<'_> {
    /// Reads of this layout for a question, which leaves no trace: the
    /// delivery does not depend on what was looked at.
    fn map<'m>(&'m mut self, nav: &'m Navigation) -> Map<'m> {
        let owners = self.owners.clone();
        Map::new(self.sim, self.store, nav, self.revision, owners)
    }

    /// Do this with these closures in the store, and take them out again with
    /// whatever else it put there, also if it panics.
    fn with<T>(&mut self, tried: &mut Tried, run: impl FnOnce(&mut Self, &mut Tried) -> T) -> T {
        let before = self.store.plots.clone();
        tried
            .closures
            .iter()
            .for_each(|c| c.lay(self.sim, self.store));
        let done = catch_unwind(AssertUnwindSafe(|| run(self, tried)));
        self.store.plots = before;
        match done {
            Ok(done) => {
                self.forget(&tried.closures);
                done
            }
            Err(panic) => {
                self.sim.pages.clear();
                resume_unwind(panic)
            }
        }
    }

    fn forget(&mut self, closures: &[Closure]) {
        let pages = &mut self.sim.pages;
        pages.retain(|p| !closures.iter().any(|c| c.dirty.contains(&p.key)));
    }
}

/// The delivery and the layout with what a script ordered on one piece of
/// news, until the engine takes all of it or none.
pub(crate) struct Tried {
    traffic: Traffic,
    /// Who works where after it, once an order changed that. The next order on
    /// the same news goes by this.
    people: Option<People>,
    nav: Arc<Navigation>,
    closures: Vec<Closure>,
}

/// The ground as the region worker reads it for itself.
struct Here<'m, 'a>(&'m mut Land<'a>);

impl Ground for Here<'_, '_> {
    fn tile(&mut self, key: Key, asked: &Asked) -> Result<Arc<Tile>, String> {
        (self.0.sim).tile(self.0.store, &asked.layout, asked.revision, key)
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
    /// What the closures among them come to, in the same order.
    pub closures: Vec<Closure>,
}

/// A part that is broken and can go up again now.
#[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
pub(crate) struct Broken {
    pub site: String,
    pub part: String,
    /// The work that is ordered for it, if any is.
    pub order: Option<String>,
}

#[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
impl<'a> Valley<'a> {
    /// One to try a script on, without the land.
    pub fn imagined(
        traffic: Traffic,
        people: &'a People,
        nav: &Arc<Navigation>,
        side: i32,
        book: &'a Book,
    ) -> Self {
        Self {
            traffic,
            people: Cow::Borrowed(people),
            nav: nav.clone(),
            side,
            now: Moment::default(),
            book,
            tellers: Tellers::default(),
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
        let (Some(land), Some(asked)) = (&self.land, &self.asked) else {
            return Ok(Seen::default());
        };
        let census = Cache::census(&self.people, Some(&self.traffic))?;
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
            told_by: self.tellers.people.get(id).cloned(),
            to: match sent {
                Some(Place::Site(site)) => Some(site.clone()),
                _ => None,
            },
            fallen: person.fallen(),
        })
    }

    /// Every place at a job, with who has it and who comes to it.
    pub fn places(&self) -> Vec<Opening> {
        self.traffic.openings()
    }

    /// What is left of a part of a site. None if it does not stand.
    pub fn part(&self, site: &str, part: &str) -> Result<Option<Condition>, String> {
        let Some(land) = &self.land else {
            return Ok(None);
        };
        let takes = land.borrow_mut().map(&self.nav).takes(site, part);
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
        let mut land = land.borrow_mut();
        let mut map = land.map(&self.nav);
        Ok(
            (map.stop(kind, to, &self.traffic.claims(seat))).and_then(|goal| {
                if goal == start {
                    return Ok(0.);
                }
                let way = (self.traffic).way_of(kind, seat, [&start, &goal], &mut map)?;
                Ok(way.metres())
            }),
        )
    }

    /// Every part that is broken and rests on nothing else that is, whatever
    /// broke it.
    pub fn broken(&self) -> Vec<Broken> {
        let mut sites: BTreeMap<String, crate::Site> = (self.nav.passages.iter())
            .map(|(id, site)| (id.clone(), (**site).clone()))
            .collect();
        if let Some(land) = &self.land {
            let land = land.borrow();
            let plots = land.store.plots.iter();
            sites.extend(plots.filter_map(|(id, p)| Some((id.clone(), p.site()?.clone()))));
        }
        let mut all = Vec::new();
        for (id, site) in sites {
            for part in &site.broken {
                if site.clone().mend_part(part).is_err() {
                    continue;
                }
                let (id, part) = (id.clone(), part.clone());
                let repair = Job::Repair {
                    id: id.clone(),
                    part: part.clone(),
                };
                let works = self.traffic.builds().iter();
                let order = works.filter(|b| b.open()).find(|b| b.work == repair);
                all.push(Broken {
                    order: order.map(|b| b.id.clone()),
                    site: id,
                    part,
                });
            }
        }
        all
    }

    /// Every order for work in this delivery, the oldest first, with who gave
    /// it.
    pub fn works(&self) -> impl Iterator<Item = (&Build, Option<&String>)> {
        let works = self.traffic.builds().iter().enumerate();
        works.map(|(n, b)| (b, self.tellers.works.get(n)))
    }

    /// Every gate that is shut and the road that is closed, with who last did
    /// it.
    pub fn shut(&self) -> impl Iterator<Item = (&String, Option<String>)> {
        let gates = self.nav.gates().filter(|(_, gate)| gate.gate_closed());
        let shut = gates.map(|(id, _)| id).chain(&self.nav.closed);
        shut.map(|id| (id, self.turned(id).told_by))
    }

    /// Whether a gate or a road is open, and who made it so and when, or None
    /// if there is none.
    pub fn passage(&self, id: &str) -> Option<(bool, Turned)> {
        let gate = self.nav.gates().find(|(gate, _)| *gate == id);
        let gate = gate.map(|(_, gate)| !gate.gate_closed());
        let road = || {
            let open = self.nav.closed.as_deref() != Some(id);
            (self.nav.roads().any(|(road, _)| road == id)).then_some(open)
        };
        Some((gate.or_else(road)?, self.turned(id)))
    }

    fn turned(&self, id: &str) -> Turned {
        self.tellers.turned.get(id).cloned().unwrap_or_default()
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

    /// A copy to try the orders of one piece of news on.
    pub fn copy(&self) -> Tried {
        Tried {
            traffic: self.traffic.clone(),
            people: None,
            nav: self.nav.clone(),
            closures: Vec::new(),
        }
    }

    /// Go on from what the engine took. The next news finds it so.
    pub fn accept(&mut self, taken: Tried) {
        self.traffic = taken.traffic;
        if let Some(people) = taken.people {
            self.people = Cow::Owned(people);
        }
        let Some(land) = self.land.as_mut().filter(|_| !taken.closures.is_empty()) else {
            return;
        };
        let land = land.get_mut();
        (taken.closures.iter()).for_each(|c| c.lay(land.sim, land.store));
        land.closures.extend(taken.closures);
        Closed::keep(&mut land.sim.closed, &taken.nav, land.revision);
        if let Some(asked) = &mut self.asked {
            asked.layout = taken.nav.clone();
        }
        self.nav = taken.nav;
    }

    /// Take an order on a copy of the delivery, by the handler that takes the
    /// player's, and refuse it for the same reasons. What was worked out of it
    /// is written into it. A group order that somebody cannot follow leaves
    /// the copy as it was, and they are the answer.
    pub fn take(&self, copy: &mut Tried, order: &mut Action) -> Result<Vec<Refused>, String> {
        match order {
            Action::Reorder { request, units } => copy.traffic.reorder(*request, *units)?,
            Action::SetNeed {
                site,
                good,
                schedule,
            } => (copy.traffic).set_need(site, good, *schedule, &|id| self.nav.stands(id))?,
            _ => {
                if let Some(land) = &self.land {
                    return (land.borrow_mut())
                        .with(copy, |land, copy| self.take_there(land, copy, order));
                }
            }
        }
        Ok(Vec::new())
    }

    /// The same for an order that has to do with the land.
    fn take_there(
        &self,
        land: &mut Land<'_>,
        copy: &mut Tried,
        order: &mut Action,
    ) -> Result<Vec<Refused>, String> {
        let nav = copy.nav.clone();
        let mut stage = Stage::new(&nav, land.header, land.revision);
        let prepared = |copy: &Tried, land: &Land<'_>| Prepared {
            trial: Trial::Traffic(copy.traffic.clone()),
            owners: land.owners.clone().into(),
            hired: None,
            must: false,
        };
        let after = match order {
            Action::Duty { .. }
            | Action::Send { .. }
            | Action::Strike { .. }
            | Action::TakeLoad { .. }
            | Action::CancelWork { .. } => {
                let mut map = land.map(&nav);
                let _: Given = carrier_order(&mut copy.traffic, &mut map, order)?;
                land.owners = map.owners;
                return Ok(Vec::new());
            }
            Action::Employ {
                resident,
                site,
                makes,
                instead_of,
            } => {
                let job = crate::people::Job {
                    site: site.clone(),
                    makes: makes.clone(),
                };
                let people = copy
                    .people
                    .get_or_insert_with(|| self.people.clone().into_owned());
                let hire = people.job_order(resident, job, instead_of.as_ref())?;
                let mut map = land.map(&nav);
                let order = Action::Hire(Box::new(hire.clone()));
                let _: Given = carrier_order(&mut copy.traffic, &mut map, &order)?;
                land.owners = map.owners;
                people.job_given(&hire, &copy.traffic);
                return Ok(Vec::new());
            }
            Action::Group { people, order } => {
                if people.is_empty() {
                    return Err(NOBODY.into());
                }
                let mut map = land.map(&nav);
                let mut tried = copy.traffic.clone();
                if let Err(mut cannot) = tried.order_group(people, order, &mut map) {
                    // A script can name anybody.
                    for one in &mut cannot {
                        if self.people.get(&one.resident).is_none() {
                            one.why = "There is no such person".into();
                        }
                    }
                    return Ok(cannot);
                }
                land.owners = map.owners;
                copy.traffic = tried;
                return Ok(Vec::new());
            }
            Action::OrderWork {
                work,
                worker,
                takes,
                from,
            } => {
                let asked = build::Asked {
                    work: work.clone(),
                    worker: worker.clone(),
                    takes: takes.clone(),
                    from: from.clone(),
                };
                let people = copy.people.as_ref().unwrap_or(&self.people);
                let before = prepared(copy, land);
                stage.mind_orders(Some(&before), land.sim, land.store);
                let (after, taken) = build::order(
                    &stage, asked, people, before, land.sim, land.store,
                )
                .map_err(|why| match &*work {
                    Job::Repair { id, .. } => format!("{id}: {why}"),
                    _ => why,
                })?;
                order.settle(&taken);
                after
            }
            Action::GateClosure { .. } | Action::RoadClosure { .. } => {
                let before = prepared(copy, land);
                let (after, closed) =
                    closure(&mut stage, &nav, order, before, land.sim, land.store)?;
                copy.nav = closed.navigation.clone();
                copy.closures.push(closed);
                after
            }
            _ => unreachable!("no script can order this"),
        };
        let Trial::Traffic(traffic) = after.trial else {
            unreachable!("a delivery")
        };
        copy.traffic = traffic;
        land.owners = (*after.owners).clone();
        Ok(Vec::new())
    }
}

/// Tell the rule everything the last tick brought, in order. What it orders
/// on one piece of news is done before it hears the next.
pub(super) fn hear(
    hearing: Hearing,
    sim: &mut Simulation,
    store: &mut Store,
    header: &Header,
) -> Result<Heard, String> {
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
    let revision = asked.revision;
    if sim.revision != revision {
        return Err("stale physical read".into());
    }
    Closed::keep(&mut sim.closed, &asked.layout, revision);
    let before = store.plots.clone();
    let mut valley = Valley {
        traffic,
        people: Cow::Owned(people),
        nav: asked.layout.clone(),
        side: sim.side,
        now,
        book: &book,
        tellers,
        harm,
        land: Some(RefCell::new(Land {
            sim,
            store,
            header,
            revision,
            owners: (*prepared.owners).clone(),
            closures: Vec::new(),
        })),
        asked: Some(asked),
    };
    let mut orders = Vec::new();
    let mut hear_all = || {
        for (n, news) in news.iter().enumerate() {
            if let Some((given, by)) = slot.hear(&mut valley, news, n == 0)? {
                for order in &given {
                    valley.tellers.note(order, &by.script);
                    if let Some(id) = order.closes() {
                        let turned = Turned {
                            told_by: Some(by.script.clone()),
                            since: Some(now.minutes()),
                        };
                        valley.tellers.turned.insert(id.clone(), turned);
                    }
                }
                orders.extend(given.into_iter().map(|order| (order, by.clone())));
            }
        }
        Ok::<_, String>(())
    };
    let heard = hear_all();
    let mut land = valley.land.expect("the land").into_inner();
    let closures = std::mem::take(&mut land.closures);
    land.store.plots = before;
    land.forget(&closures);
    heard?;
    Ok(Heard {
        prepared: Prepared {
            trial: Trial::Traffic(valley.traffic),
            owners: land.owners.into(),
            hired: None,
            must: false,
        },
        slot,
        orders,
        closures,
    })
}
