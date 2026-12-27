//! What a rule can see of the valley, and the hearing that it is given. It
//! runs on the region worker, where the land is: a search for a way reads
//! that, and takes too long for a frame.
use super::{
    Closure, Given, Hearing, LayoutTx, Map, NOBODY, Navigation, Prepared, Stage, build,
    carrier_order, closure,
};
use crate::{
    At, Kind, PersonId, Trial,
    harm::{Condition, Target},
    motion::End,
    people::{People, Person},
    regions::{
        Action, Cache, Key, Viewer, check_point,
        harm::Part,
        losses::{Losses, Record},
        physical::{Owners, Simulation, Store, forecast::Closed},
        sight::{self, Asked, Ground, Question},
        storage::Header,
    },
    routes,
    script::{Aim, Broken, Found, Giver, Host, ScriptOrder, Slot, Tellers, Turned, Voice},
    sight::{Eye, Stands, Tile},
    sightings::{Account, Around, Book, Moment},
    traffic::{
        Denied, Doing, Traffic,
        build::{Build, Job},
        employ::Opening,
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

mod knows;
use knows::Asker;

/// The valley on the tick of an event, as every question of a script sees
/// it. Nothing here changes any of it: an order is tried on a copy of the
/// delivery, and what a script asks is answered as things stood before it.
///
/// A question that only looks reads the fields. One about the land is a
/// method that borrows `land` for as long as it takes. What is true of people
/// a script gets only through an [`Asker`].
pub(crate) struct Valley<'a> {
    pub traffic: Traffic,
    /// Who is here, with the work that was given to them up to here.
    people: Cow<'a, People>,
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
    lost: Record,
    /// None where a script is only tried before it is applied.
    land: Option<RefCell<Land<'a>>>,
    /// The layout and the air on this tick, for whoever looks.
    asked: Option<Asked>,
    /// What is written on people and buildings, with the orders up to here.
    marks: crate::marks::Marks,
}

struct Land<'a> {
    sim: &'a mut Simulation,
    store: &'a mut Store,
    header: &'a Header,
    revision: i64,
    owners: Owners,
    closures: Vec<Closure>,
    tx: LayoutTx,
}

impl Land<'_> {
    fn map<'m>(&'m mut self, nav: &'m Navigation) -> Map<'m> {
        let owners = self.owners.clone();
        Map::new(self.sim, self.store, nav, self.revision, owners)
    }

    fn with<T>(&mut self, tried: &mut Tried, run: impl FnOnce(&mut Self, &mut Tried) -> T) -> T {
        let mut tx = LayoutTx::empty();
        for c in &tried.closures {
            tx.push(self.sim, self.store, &c.plots, &c.dirty);
        }
        let done = catch_unwind(AssertUnwindSafe(|| run(self, tried)));
        match done {
            Ok(done) => {
                tx.rollback(self.sim, self.store);
                done
            }
            Err(panic) => {
                tx.rollback(self.sim, self.store);
                self.sim.pages.clear();
                resume_unwind(panic)
            }
        }
    }
}

/// The delivery and the layout with what a script ordered on one piece of
/// news, until the engine takes all of it or none.
#[derive(Clone)]
pub(crate) struct Tried {
    traffic: Traffic,
    /// Who works where after it, once an order changed that. The next order on
    /// the same news goes by this.
    people: Option<People>,
    nav: Arc<Navigation>,
    closures: Vec<Closure>,
    /// The marks once an order changed them.
    marks: Option<crate::marks::Marks>,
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

/// The delivery after a rule heard the news of a tick, and what it ordered.
pub(in crate::regions) struct Heard {
    pub prepared: Prepared,
    pub slot: Slot,
    pub orders: Vec<(Action, Giver)>,
    /// What the closures among them come to, in the same order.
    pub closures: Vec<Closure>,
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
            lost: Record::default(),
            land: None,
            asked: None,
            marks: Default::default(),
        }
    }

    /// What an account has of the ground within so many metres.
    fn around(&self, account: &Account, at: DVec2, metres: f64) -> Result<Around, String> {
        check_point(self.side, at)?;
        if !(metres >= 0. && metres.is_finite()) {
            return Err(format!("{metres} is no distance"));
        }
        let blank = self.book.blank(self.side);
        let called = |id: &PersonId| self.people.called(id);
        account.around(at, metres, &blank, self.now, called)
    }

    /// How one point looks to a person or from a tower on this tick. It is the
    /// answer to the player's question, with the ground read here: nothing in
    /// it depends on when it is asked or what was loaded. Nobody sees anything
    /// while a script is tried, nor once they have fallen.
    fn sight(&self, viewer: Viewer, at: DVec2) -> Result<Option<crate::sight::Sighting>, String> {
        let eye = self.eye(viewer, Some(at))?;
        Ok(eye.and_then(|(question, stands, eye)| question.point(&stands, &eye)))
    }

    /// What stands in someone's view within so many metres, those that hide
    /// the most ground first, as `sight` sees it.
    fn seen(&self, viewer: Viewer, metres: f64) -> Result<Vec<String>, String> {
        if !(metres >= 0. && metres.is_finite()) {
            return Err(format!("{metres} is no distance"));
        }
        let (Some((_, stands, eye)), Some(asked)) = (self.eye(viewer, None)?, &self.asked) else {
            return Ok(Vec::new());
        };
        let view = stands.view(&eye, &asked.air, metres);
        let ids = view.blockers.into_iter().map(|b| b.id.to_string());
        Ok(ids.collect())
    }

    fn eye(
        &self,
        viewer: Viewer,
        at: Option<DVec2>,
    ) -> Result<Option<(Question, Stands, Eye)>, String> {
        if let Viewer::Person(id) = &viewer
            && self.people.get(id).is_some_and(|p| p.fallen())
        {
            return Ok(None);
        }
        let missing = viewer.missing();
        let (Some(land), Some(asked)) = (&self.land, &self.asked) else {
            return Ok(None);
        };
        let census = Cache::census(&self.people, Some(&self.traffic))?;
        let at = at.map(|at| (at, None));
        let question = Question::new(viewer, census, at, self.side, asked.clone())?;
        let question = question.ok_or_else(|| missing.clone())?;
        let mut stands = Stands::new(self.side);
        let eye: Eye = sight::eye(&question, &mut stands, &mut Here(&mut land.borrow_mut()))?
            .ok_or(missing)?;
        Ok(Some((question, stands, eye)))
    }

    fn whereabouts(&self, id: &PersonId) -> Result<Found, String> {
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
            told: self.tellers.people.get(id).cloned().unwrap_or_default(),
            group: agent.and_then(|a| Some(a.called.as_ref()?.group)),
            strikes: agent.is_some_and(|a| a.strikes()),
            striking: (agent.and_then(|a| a.strike.as_ref())).and_then(|s| match s.now()? {
                Target::Part { site, part } => Some(Aim::Part {
                    site: site.clone(),
                    part: part.clone(),
                    waits: s.waits.is_some(),
                }),
                Target::Person(_) | Target::Kinds(_) => Some(Aim::Person),
            }),
            to: match sent {
                Some(Place::Site(site)) => Some(site.clone()),
                _ => None,
            },
            fallen: person.fallen(),
        })
    }

    /// Every place at a job, with who has it and who comes to it.
    fn places(&self) -> Vec<Opening> {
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

    /// Each part of a site that stands, what it rests on and what is left of
    /// it. None while a script is tried, or of a site that is gone.
    pub fn parts(&self, site: &str) -> Result<Vec<crate::script::Standing>, String> {
        let Some(land) = &self.land else {
            return Ok(Vec::new());
        };
        let parts = land.borrow_mut().map(&self.nav).parts_of(site)?;
        let now = |(part, on, takes): (&str, &[String], _)| crate::script::Standing {
            part: part.to_owned(),
            on: on.to_vec(),
            now: (self.harm.get(&(site.to_owned(), part.to_owned())).copied())
                .unwrap_or_else(|| Condition::after(0, takes)),
        };
        Ok(parts.into_iter().map(now).collect())
    }

    /// Of what kind somebody is, where they would set out from now, and their
    /// seat. Whoever has no seat has everyone in their way.
    fn sets_out(&self, id: &PersonId, person: &Person) -> Result<(Kind, End, usize), String> {
        if let Some(seat) = self.traffic.seat(id) {
            return Ok((person.kind, self.leaves(seat)?, seat));
        }
        let work = person.work.as_ref().map(|job| &job.site);
        let start = match (person.home.as_ref().or(work), &person.out) {
            (Some(site), _) => End::Door(site.clone()),
            (None, Some(out)) => out.at.clone(),
            (None, None) => return Err(format!("{id} is nowhere yet")),
        };
        Ok((person.kind, start, self.traffic.agents.len()))
    }

    /// How far someone would walk to a place among the people of `t`, by the
    /// search that shows the player the way before a click. Or why they would
    /// not get there. From a building it is the way of the kind that lives in
    /// them.
    fn way(
        &self,
        t: &Traffic,
        (kind, start, seat): (Kind, End, usize),
        to: &Place,
    ) -> Result<f64, Denied> {
        let Some(land) = &self.land else {
            return Err("No way is looked for while a script is tried".into());
        };
        let mut land = land.borrow_mut();
        let mut map = land.map(&self.nav);
        let goal = map.stop(kind, to, &t.claims(seat))?;
        if goal == start {
            return Ok(0.);
        }
        let way = t.way_of(kind, seat, [&start, &goal], &mut map)?;
        Ok(way.metres())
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

    /// What was lost since then, by the orders up to here.
    fn losses(&self, since: f64) -> Result<Losses, String> {
        (self.lost).since(since, self.now, &self.people, Some(&self.traffic))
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
            marks: None,
        }
    }

    /// Go on from what the engine took. The next news finds it so.
    pub fn accept(&mut self, taken: Tried) {
        self.traffic = taken.traffic;
        if let Some(people) = taken.people {
            self.people = Cow::Owned(people);
        }
        if let Some(marks) = taken.marks {
            self.marks = marks;
        }
        let Some(land) = self.land.as_mut().filter(|_| !taken.closures.is_empty()) else {
            return;
        };
        let land = land.get_mut();
        for c in &taken.closures {
            land.tx.push(land.sim, land.store, &c.plots, &c.dirty);
        }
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
    fn take(
        &self,
        copy: &mut Tried,
        order: &mut Action,
    ) -> Result<Vec<(PersonId, Denied)>, Denied> {
        match order {
            // Nothing in the valley changes: the engine opens it once it has
            // the rest.
            Action::ShowLosses { since } => self.losses(since.unwrap_or(0.)).map(drop)?,
            Action::Reorder { request, units } => copy.traffic.reorder(*request, *units)?,
            Action::SetNeed {
                site,
                good,
                schedule,
            } => (copy.traffic).set_need(site, good, *schedule, &|id| self.nav.houses(id))?,
            Action::Mark {
                mark,
                set,
                people,
                sites,
            } => {
                let marks = copy.marks.get_or_insert_with(|| self.marks.clone());
                let person = |id: &PersonId| self.people.get(id).is_some();
                let site = |id: &str| self.nav.paths.contains_key(id);
                let here = crate::marks::Here {
                    person: &person,
                    site: &site,
                };
                marks.set(mark, *set, people, sites, here)?;
            }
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
    ) -> Result<Vec<(PersonId, Denied)>, Denied> {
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
            | Action::OrderGood { .. }
            | Action::CancelWork { .. }
            | Action::Employ { .. } => {
                let mut map = land.map(&nav);
                let _: Given = carrier_order(&mut copy.traffic, &mut map, order)?;
                land.owners = map.owners;
                if let Some((who, job, instead_of)) = order.job() {
                    let people = copy
                        .people
                        .get_or_insert_with(|| self.people.clone().into_owned());
                    people.job_given(who, job, instead_of);
                }
                return Ok(Vec::new());
            }
            Action::Group { people, order } => {
                if people.is_empty() {
                    return Err(NOBODY.into());
                }
                let mut map = land.map(&nav);
                let mut tried = copy.traffic.clone();
                if let Err(cannot) = tried.order_group(people, order, &mut map) {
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
                let (after, taken) =
                    build::order(&stage, asked, people, before, land.sim, land.store)?;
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

impl<'a> Host for Valley<'a> {
    type Tried = Tried;
    type Ask<'v>
        = Asker<'v, 'a>
    where
        Self: 'v;

    fn traffic_mut(&mut self) -> &mut Traffic {
        &mut self.traffic
    }

    fn ask<'v>(&'v self, voice: &'v Voice) -> Self::Ask<'v> {
        Asker::new(self, voice)
    }

    fn copy(&self) -> Self::Tried {
        Valley::copy(self)
    }

    fn take(
        &self,
        voice: &Voice,
        copy: &mut Self::Tried,
        order: &mut ScriptOrder,
    ) -> Result<Vec<(PersonId, Denied)>, Denied> {
        let mut action = Action::from(order.clone());
        let refused = Asker::new(self, voice).take(copy, &mut action)?;
        if let (
            ScriptOrder::OrderWork {
                work,
                worker,
                takes,
                from,
            },
            Action::OrderWork {
                work: settled_work,
                worker: settled_worker,
                takes: settled_takes,
                from: settled_from,
            },
        ) = (order, action)
        {
            *work = settled_work;
            *worker = settled_worker;
            *takes = settled_takes;
            *from = settled_from;
        }
        Ok(refused)
    }

    fn accept(&mut self, taken: Self::Tried) {
        Valley::accept(self, taken);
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
        lost,
        asked,
        marks,
    } = hearing;
    let Trial::Traffic(traffic) = prepared.trial else {
        return Err("start a supply trial first".into());
    };
    let revision = asked.revision;
    if sim.revision != revision {
        return Err("stale physical read".into());
    }
    Closed::keep(&mut sim.closed, &asked.layout, revision);
    let mut valley = Valley {
        traffic,
        people: Cow::Owned(people),
        nav: asked.layout.clone(),
        side: sim.side,
        now,
        book: &book,
        tellers,
        harm,
        lost,
        land: Some(RefCell::new(Land {
            sim,
            store,
            header,
            revision,
            owners: (*prepared.owners).clone(),
            closures: Vec::new(),
            tx: LayoutTx::empty(),
        })),
        asked: Some(asked),
        marks,
    };
    let mut orders = Vec::new();
    let mut hear_all = || {
        for (n, news) in news.iter().enumerate() {
            for (order, by) in slot.hear(&mut valley, news, n == 0)? {
                let order = Action::from(order);
                valley.tellers.note(
                    order.told(),
                    matches!(order, Action::OrderWork { .. }),
                    &by.script,
                    Some(now.minutes()),
                );
                if let Some(id) = order.closes() {
                    let turned = Turned {
                        told_by: Some(by.script.clone()),
                        since: Some(now.minutes()),
                    };
                    valley.tellers.turned.insert(id.clone(), turned);
                }
                orders.push((order, by));
            }
        }
        Ok::<_, String>(())
    };
    let heard = hear_all();
    let mut land = valley.land.expect("the land").into_inner();
    let closures = std::mem::take(&mut land.closures);
    land.tx.rollback(land.sim, land.store);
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
