//! Work that was ordered, on the storage owner: what an order comes to on
//! this land, and the edit it ends in. That edit is the one a player makes
//! at once, by the same rules.
use super::{
    Action, Arc, Header, Map, Navigation, Prepared, Profiles, Simulation, Stage, Store, Trial,
    Update, barrier, plots, prepare,
};
use crate::{
    Kind,
    barrier::Takes,
    motion::End,
    people::{People, PersonId},
    regions::storage::Plot,
    routes,
    spatial::Bounds,
    traffic::{
        Amount, SupplyMap, Traffic,
        build::{Drop, Job, Ordered, Taken},
        walk::{Place, Ways},
    },
};
use glam::DVec2;

/// From a piece to whoever works on it.
const REACH: f64 = 1.;

impl From<Job> for Action {
    fn from(job: Job) -> Self {
        let Job::Repair { id, part } = job;
        Self::Repair { id, part }
    }
}

/// What a player says of an order. The rest is worked out here.
pub(super) struct Asked {
    pub work: Job,
    pub worker: Option<PersonId>,
    pub takes: Option<Takes>,
    pub from: Option<Vec<String>>,
}

/// The ground an edit builds on, and what its parts take.
struct Lot {
    takes: Takes,
    pieces: Vec<Bounds>,
}

impl Lot {
    fn clear(&self, p: DVec2) -> bool {
        (self.pieces.iter()).all(|b| (p - p.clamp(b.min, b.max)).length() >= routes::SETBACK)
    }
}

fn traffic(prepared: &mut Prepared) -> Result<&mut Traffic, String> {
    match &mut prepared.trial {
        Trial::Traffic(t) if !t.crews().is_empty() => Ok(t),
        _ => Err("Nobody carries goods now · Start work first".into()),
    }
}

/// Take an order for work, or say why not. Nothing of the layout changes.
pub(super) fn order(
    stage: &Stage<'_>,
    asked: Asked,
    mut prepared: Prepared,
    sim: &mut Simulation,
    store: &mut Store,
) -> Result<Update, String> {
    let Asked {
        work,
        worker,
        takes,
        from,
    } = asked;
    let people = (prepared.hired.take()).expect("everyone here comes with an order");
    let owners = (*prepared.owners).clone();
    let t = traffic(&mut prepared)?;
    if t.builds().iter().any(|b| b.open() && b.work == work) {
        return Err("That is ordered already".into());
    }
    let lot = lot(stage, &work, sim, store)?;
    let takes = takes.unwrap_or(lot.takes.clone());
    takes.check()?;
    let mut map = stage.map(sim, store);
    map.owners = owners;
    let id = t.next_build()?;
    let drop = drop(&mut map, t, &lot)?;
    map.drops = t.drops();
    map.drops.insert(id.clone(), drop);
    let from = match from {
        Some(from) if from.len() == takes.goods.len() => from,
        Some(_) => return Err("name one place for each of the goods".into()),
        None => (takes.goods.iter())
            .map(|a| source(&mut map, t, a, (&id, drop.road)))
            .collect::<Result<_, _>>()?,
    };
    let spot = spot(&mut map, t, &lot, drop)?;
    let ordered = Ordered {
        work: work.clone(),
        takes: takes.clone(),
        from: from.clone(),
        drop,
        spot: spot.clone(),
    };
    t.order_work(ordered, &mut Profiles::new(&mut map))?;
    let build = t.builds().len() - 1;
    let worker = hire(&mut map, t, &people, build, worker, &spot)?;
    prepared.owners = map.owners.into();
    Ok(Update::Ordered(
        prepared,
        Taken {
            order: id,
            work,
            takes,
            from,
            worker,
        },
    ))
}

/// Plan the edit as if nobody were about: whoever is there now is not there
/// when it is done.
fn lot(
    stage: &Stage<'_>,
    work: &Job,
    sim: &mut Simulation,
    store: &mut Store,
) -> Result<Lot, String> {
    let action = Action::from(work.clone());
    let edit = barrier::Edit::of(&action).expect("an edit of parts");
    let planned = (stage.map(&mut *sim, &*store)).plan_barriers(stage.header, edit)?;
    let mut takes = Takes::default();
    let mut pieces = Vec::new();
    for (_, plot) in &planned.plots {
        let Some(site) = plot.as_ref().and_then(Plot::site) else {
            continue;
        };
        pieces.push(site.padded(0.).bounds());
        takes.add(&match &planned.broken {
            Some(b) => {
                let parts = std::iter::once(&b.part).chain(&b.dropped);
                site.costs(parts.map(String::as_str))?
            }
            None => site.costs(site.standing_parts())?,
        })?;
    }
    plots::preview(stage, &planned, None, sim, store, &mut Vec::new())?;
    Ok(Lot { takes, pieces })
}

/// Beside the road nearest to the work, clear of what will stand there.
fn drop(map: &mut Map<'_>, t: &Traffic, lot: &Lot) -> Result<Drop, String> {
    let middle = |b: &Bounds| 0.5 * (b.min + b.max);
    let roads: Vec<DVec2> = (lot.pieces.iter())
        .flat_map(|b| (map.nav.roads()).map(move |(_, road)| routes::closest(middle(b), road)))
        .collect();
    let near = |p: &DVec2| {
        let far = lot.pieces.iter().map(|b| middle(b).distance(*p));
        far.fold(f64::INFINITY, f64::min)
    };
    let at = (roads.into_iter())
        .min_by(|a, b| near(a).total_cmp(&near(b)))
        .ok_or("there is no road to bring goods by")?;
    let claims = t.claims(t.agents.len());
    match map.stop(Kind::default(), &Place::Ground(at.to_array()), &claims)? {
        End::Beside { road, side } if lot.clear(side) => Ok(Drop { road, side }),
        _ => Err("there is no room by the road to set goods down".into()),
    }
}

/// Where the worker stands: beside a piece, on the side the goods come to if
/// there is room.
fn spot(map: &mut Map<'_>, t: &Traffic, lot: &Lot, drop: Drop) -> Result<End, String> {
    let mut claims = t.claims(t.agents.len());
    claims.spots.push(drop.side);
    let mut aims: Vec<DVec2> = (lot.pieces.iter())
        .flat_map(|b| {
            let c = 0.5 * (b.min + b.max);
            [
                DVec2::new(c.x, b.min.y - REACH),
                DVec2::new(c.x, b.max.y + REACH),
                DVec2::new(b.min.x - REACH, c.y),
                DVec2::new(b.max.x + REACH, c.y),
            ]
        })
        .filter(|p| lot.clear(*p))
        .collect();
    aims.sort_by(|a, b| (a.distance(drop.side)).total_cmp(&b.distance(drop.side)));
    for aim in aims.into_iter().take(8) {
        map.cost.visits = 0;
        if let Ok(end) = map.stop(Kind::default(), &Place::Ground(aim.to_array()), &claims)
            && end.spot().is_some_and(|p| lot.clear(p))
        {
            return Ok(end);
        }
    }
    Err("there is no room beside it to work".into())
}

/// The place nearest by road that can spare all of it. Or else one that can
/// spare some, or that keeps or makes it and may have some later.
fn source(
    map: &mut Map<'_>,
    t: &Traffic,
    takes: &Amount,
    (order, to): (&str, DVec2),
) -> Result<String, String> {
    let good = takes.good.as_str();
    let known = |id: &str| {
        let role = map.nav.paths.get(id)?.role;
        let entry = role.entry();
        let keeps = entry.keeps.iter().any(|g| g == good) || role.employs(Some(good));
        let spare = t.spares(id, good)?;
        (keeps || spare != 0).then_some((spare < takes.units, spare == 0))
    };
    let mut places: Vec<_> = (map.nav.paths.iter())
        .filter_map(|(id, door)| Some((known(id)?, door.center.distance(to), id.clone())))
        .collect();
    places.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut why = None;
    let mut best: Option<((bool, bool), f64, String)> = None;
    for (class, straight, id) in places {
        // No road is shorter than the straight line.
        if (best.as_ref()).is_some_and(|b| b.0 != class || b.1 <= straight) {
            break;
        }
        match Profiles::new(map).leg(&id, order, crate::traffic::LOADED_WIDTH) {
            Ok(leg) if best.as_ref().is_none_or(|b| leg.length() < b.1) => {
                best = Some((class, leg.length(), id));
            }
            Ok(_) => {}
            Err(e) => why = why.or(Some(e)),
        }
    }
    best.map(|(.., id)| id).ok_or_else(|| {
        let name = crate::roles::good(good).map_or(good, |g| &g.name);
        why.unwrap_or_else(|| format!("Nobody here keeps or makes {name} and carries it out"))
    })
}

/// Everyone who can work and has nothing to do, the nearest first, with the
/// house they would set out from unless they are out already.
fn idle(
    nav: &Navigation,
    t: &Traffic,
    people: &People,
    at: DVec2,
) -> Vec<(PersonId, Kind, Option<String>)> {
    let mut idle: Vec<_> = (people.iter())
        .filter(|(_, p)| p.kind.works() && p.work.is_none() && p.out.is_none())
        .filter_map(|(id, p)| {
            let (from, home) = match t.stranded(id) {
                Some(from) => (from, None),
                None if t.seat(id).is_some() => return None,
                None => (nav.paths.get(p.home.as_ref()?)?.center, p.home.clone()),
            };
            Some((from.distance(at), (id.clone(), p.kind, home)))
        })
        .collect();
    idle.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.0.cmp(&b.1.0)));
    idle.into_iter().map(|(_, who)| who).collect()
}

/// Give the work to whom the player named, or to the nearest who can work
/// and has nothing to do. None if there is nobody.
fn hire(
    map: &mut Map<'_>,
    t: &mut Traffic,
    people: &People,
    build: usize,
    named: Option<PersonId>,
    spot: &End,
) -> Result<Option<PersonId>, String> {
    if let Some(id) = named {
        let person = people
            .get(&id)
            .ok_or_else(|| format!("nobody here is {id}"))?;
        if !person.kind.works() {
            return Err(format!("{} cannot do such work", person.name));
        }
        if person.fallen() {
            return Err(format!("{} has fallen", person.name));
        }
        if t.builds_on(&id).is_some() {
            return Err(format!("{} has something to build already", person.name));
        }
        map.cost.visits = 0;
        t.give_work(
            build,
            (id.clone(), person.kind, person.home.clone()),
            spot.clone(),
            map,
        )?;
        return Ok(Some(id));
    }
    let at = spot.spot().expect("somewhere to stand");
    for who in idle(map.nav, t, people, at).into_iter().take(8) {
        map.cost.visits = 0;
        let id = who.0.clone();
        if t.give_work(build, who, spot.clone(), map).is_ok() {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// Look again for a worker, or for the way home of one who is done.
fn find_people(
    stage: &Stage<'_>,
    build: usize,
    prepared: &mut Prepared,
    people: &People,
    sim: &mut Simulation,
    store: &mut Store,
) -> Result<(), String> {
    let owners = (*prepared.owners).clone();
    let t = traffic(prepared)?;
    t.look_later(build);
    let b = t.builds()[build].clone();
    if b.open() && idle(stage.nav, t, people, b.spot).is_empty() {
        return Ok(());
    }
    let lot = (b.open().then(|| lot(stage, &b.work, sim, store))).transpose()?;
    let mut map = stage.map(sim, store);
    map.owners = owners;
    if let Some(lot) = lot {
        let spot = spot(&mut map, t, &lot, b.drop)?;
        hire(&mut map, t, people, build, None, &spot)?;
    } else {
        t.go_home(build, &mut map);
    }
    prepared.owners = map.owners.into();
    Ok(())
}

/// Make the edit a piece of work ends in, or hold it until the place is
/// free. The update is that edit's own. Work that is not through finds its
/// people instead.
pub(in crate::regions) fn stand(
    build: usize,
    mut prepared: Prepared,
    sim: &mut Simulation,
    store: &mut Store,
    nav: &Arc<Navigation>,
    header: &Header,
    revision: i64,
) -> Result<Update, String> {
    let people = (prepared.hired.take()).expect("everyone here comes along");
    let Trial::Traffic(t) = &prepared.trial else {
        unreachable!("a delivery with work")
    };
    if t.due_build() != Some(build) {
        let stage = Stage {
            nav,
            header,
            revision,
            preview: None,
            fitted: None,
            released: false,
        };
        // If the place is not free now, the next look may find it so.
        let _not_yet = find_people(&stage, build, &mut prepared, &people, sim, store);
        return Ok(Update::Held(prepared));
    }
    let edit = Action::from(t.builds()[build].work.clone());
    let before = prepared.clone();
    let made = prepare(edit, Some(prepared), sim, store, nav, header, revision);
    let mut update = match made {
        Ok(update) => update,
        Err(why) => {
            let mut held = before;
            let Trial::Traffic(t) = &mut held.trial else {
                unreachable!("a delivery with work")
            };
            t.hold_build(build, why);
            return Ok(Update::Held(held));
        }
    };
    let Update::Plots {
        navigation,
        prepared: Some(after),
        ..
    } = &mut update
    else {
        unreachable!("an edit of parts under a delivery")
    };
    let Trial::Traffic(t) = &mut after.trial else {
        unreachable!("a delivery with work")
    };
    let mut map = Map::new(sim, store, navigation, revision, (*after.owners).clone());
    t.finish_build(build, &mut map);
    after.owners = map.owners.into();
    Ok(update)
}
