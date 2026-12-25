//! Work that was ordered, on the storage owner: what an order comes to on
//! this land, and the edit it ends in. That edit is the one a player makes
//! at once, by the same rules.
use super::{
    Action, Arc, Header, MOST_BUILDINGS, Map, Navigation, Prepared, Profiles, Simulation, Stage,
    Store, Trial, Update, barrier, plots, prepare, prepare_layout,
    ways::{BY_GATE, CLEAR},
};
use crate::{
    Kind,
    barrier::Takes,
    motion::End,
    people::{People, PersonId},
    regions::{SiteEdit, SitePreview, storage::Plot},
    routes,
    spatial::{Bounds, Rect},
    traffic::{
        Amount, SupplyMap, Traffic,
        build::{Build, Drop, Job, Ordered, Taken},
        recall::SIDESTEP,
        walk::{Place, Ways},
    },
};
use glam::DVec2;

/// From a piece to whoever works on it.
const REACH: f64 = 1.;
/// How many roads are tried for one that goods can come by.
const MOST_ROADS: usize = 6;
/// How far goods and whoever stands by a way keep from it, and goods from a
/// gate.
const BESIDE: f64 = SIDESTEP + CLEAR;

impl From<Job> for Action {
    fn from(job: Job) -> Self {
        match job {
            Job::Repair { id, part } => Self::Repair { id, part },
            Job::Wall {
                id,
                points,
                openings,
                kit,
                top,
            } => Self::Wall {
                id,
                points,
                openings,
                kit,
                top,
            },
            Job::FitOpening { wall, at } => Self::FitOpening { wall, at },
            Job::Building {
                id,
                role,
                center,
                door,
                turn,
            } => Self::PlaceSite {
                id,
                role,
                center,
                door,
                turn,
            },
        }
    }
}

impl Action {
    /// The work that ends in this edit, for one that puts up something new.
    #[cfg(feature = "viewer")]
    pub(in crate::regions) fn as_job(&self) -> Option<Job> {
        Some(match self.clone() {
            Self::Wall {
                id,
                points,
                openings,
                kit,
                top,
            } => Job::Wall {
                id,
                points,
                openings,
                kit,
                top,
            },
            Self::FitOpening { wall, at } => Job::FitOpening { wall, at },
            Self::PlaceSite {
                id,
                role,
                center,
                door,
                turn,
            } => Job::Building {
                id,
                role,
                center,
                door,
                turn,
            },
            _ => return None,
        })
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
    /// The work with its place settled.
    work: Job,
    takes: Takes,
    pieces: Vec<Bounds>,
    /// What else has to be free when it stands: the steps.
    ground: Vec<Rect>,
    /// Nobody stands in a gateway.
    gates: Vec<Rect>,
    /// The door path that a building brings.
    path: Vec<DVec2>,
}

impl Lot {
    /// Whether this is off all of it, and this far off a gate.
    fn clear(&self, p: DVec2, gate: f64) -> bool {
        (self.pieces.iter()).all(|b| (p - p.clamp(b.min, b.max)).length() >= routes::SETBACK)
            && !self.ground.iter().any(|r| r.contains(p))
            && !self.gates.iter().any(|r| r.expanded(gate).contains(p))
            && (self.path.is_empty() || routes::closest(p, &self.path).distance(p) >= BESIDE)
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
    people: &People,
    mut prepared: Prepared,
    sim: &mut Simulation,
    store: &mut Store,
) -> Result<(Prepared, Taken), String> {
    let Asked {
        work,
        worker,
        takes,
        from,
    } = asked;
    let owners = (*prepared.owners).clone();
    let t = traffic(&mut prepared)?;
    let lot = lot(stage, work, sim, store)?;
    let work = lot.work.clone();
    let same =
        |b: &Build| b.work == work || work.names().is_some() && b.work.names() == work.names();
    if t.builds().iter().any(|b| b.open() && same(b)) {
        return Err("That is ordered already".into());
    }
    let takes = takes.unwrap_or(lot.takes.clone());
    takes.check()?;
    let mut map = stage.map(sim, store);
    map.owners = owners;
    let id = t.next_build()?;
    let (drop, from) = supplied(&mut map, t, &lot, (&id, &takes), from)?;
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
    let worker = hire(&mut map, t, people, build, worker, &spot)?;
    prepared.owners = map.owners.into();
    Ok((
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
    work: Job,
    sim: &mut Simulation,
    store: &mut Store,
) -> Result<Lot, String> {
    if let Job::Building { .. } = work {
        return building(stage, work, sim, store);
    }
    let action = Action::from(work.clone());
    let edit = barrier::Edit::of(&action).expect("an edit of parts");
    let planned = (stage.map(&mut *sim, &*store)).plan_barriers(stage.header, edit)?;
    let mut takes = Takes::default();
    let (mut pieces, mut gates) = (Vec::new(), Vec::new());
    for (_, plot) in &planned.plots {
        let Some(site) = plot.as_ref().and_then(Plot::site) else {
            continue;
        };
        pieces.push(site.padded(0.).bounds());
        gates.extend(site.gate().then(|| site.padded(0.)));
        // The panels beside a gate are only laid anew.
        if matches!(&work, Job::FitOpening { at, .. }
            if !site.gate() || site.center != glam::IVec2::from(*at).as_dvec2())
        {
            continue;
        }
        takes.add(&match &planned.broken {
            Some(b) => {
                let parts = std::iter::once(&b.part).chain(&b.dropped);
                site.costs(parts.map(String::as_str))?
            }
            None => site.costs(site.standing_parts())?,
        })?;
    }
    plots::preview(stage, &planned, None, sim, store, &mut Vec::new())?;
    Ok(Lot {
        work,
        takes,
        pieces,
        ground: Vec::new(),
        gates,
        path: Vec::new(),
    })
}

/// The same for a building, looked at as when it is aimed.
fn building(
    stage: &Stage<'_>,
    work: Job,
    sim: &mut Simulation,
    store: &mut Store,
) -> Result<Lot, String> {
    let Job::Building {
        id,
        role,
        center,
        door,
        turn,
    } = work
    else {
        unreachable!("a building")
    };
    let edit = SiteEdit::PlaceSite {
        id: id.clone(),
        role,
        center,
        door,
        turn,
    };
    let mut look = Stage {
        preview: Some(Box::new(SitePreview::new(edit.clone()))),
        orders: stage.orders.clone(),
        buildings: stage.buildings,
        settled: stage.settled,
        ..Stage::new(stage.nav, stage.header, stage.revision)
    };
    prepare_layout(&mut look, edit.into(), None, sim, store)?;
    let look = look.preview.expect("looked at");
    let site = look.plan.expect("a building that fits");
    let line = site.entrance().expect("building");
    Ok(Lot {
        takes: site.costs(site.standing_parts())?,
        pieces: vec![site.padded(0.).bounds()],
        ground: (look.foundation.iter())
            .flat_map(|base| base.footprints(line))
            .map(|pad| pad.expanded(routes::SETBACK))
            .collect(),
        gates: Vec::new(),
        path: look.path,
        work: Job::Building {
            id,
            role,
            center: site.center.to_array(),
            door: site.door,
            turn: Some(site.turn),
        },
    })
}

impl Map<'_> {
    /// Whether the layout has room for what is ordered, whoever is about.
    fn has_room(&mut self, header: &Header, work: &Job) -> Result<(), String> {
        let action = Action::from(work.clone());
        if let Some(edit) = barrier::Edit::of(&action) {
            return self.plan_barriers(header, edit).map(|_| ());
        }
        let Job::Building {
            id,
            role,
            center,
            door,
            turn,
        } = work
        else {
            unreachable!("a building")
        };
        if self.store.has_site(id).map_err(|e| e.to_string())? {
            return Err(format!("{id} is already in use"));
        }
        let (seed, at) = (header.recipe.seed, DVec2::from(*center));
        let mut site = (self.nav).new_building(id, seed, *role, at, *door, *turn)?;
        self.refit_site(header, id, &mut site, false, None)
            .map(|_| ())
    }
}

impl Stage<'_> {
    /// Note what is ordered and has room now. The edit that such work itself
    /// ends in minds no other.
    pub(super) fn mind_orders(
        &mut self,
        prepared: Option<&Prepared>,
        sim: &mut Simulation,
        store: &Store,
    ) {
        let Some(Trial::Traffic(t)) = prepared.map(|p| &p.trial) else {
            return;
        };
        if t.due_build().is_some() {
            self.settled = true;
            return;
        }
        let new = |b: &&Build| b.open() && matches!(b.work, Job::Building { .. });
        self.buildings = t.builds().iter().filter(new).count();
        let mut map = self.map(sim, store);
        let open = t.builds().iter().filter(|b| b.open()).map(|b| &b.work);
        self.orders = (open.filter(|work| map.has_room(self.header, work).is_ok()))
            .cloned()
            .collect();
    }

    /// Refuse an edit that leaves no room for what is ordered: something
    /// else is there, or in the last place of the town, or what it is about
    /// is gone or whole.
    pub(super) fn keeps_orders(&self, map: &mut Map<'_>) -> Result<(), String> {
        let (n, was) = (map.nav.paths.len(), self.nav.paths.len());
        if n > was && n + self.buildings > MOST_BUILDINGS {
            return Err(format!(
                "at most {MOST_BUILDINGS} streamed buildings, {} of them ordered",
                self.buildings
            ));
        }
        for work in &self.orders {
            let Err(why) = map.has_room(self.header, work) else {
                continue;
            };
            let what = match work {
                Job::Repair { .. } => {
                    return Err("Its repair is ordered · Call it off first".into());
                }
                Job::Building { .. } => "building",
                Job::Wall { .. } => "wall",
                Job::FitOpening { .. } => "gate",
            };
            // A path goes round what stands, so this one only has to wait.
            let path = [" would block the approach to ", " needs a road approach;"];
            return Err(if path.iter().any(|text| why.contains(text)) {
                format!("A door path would cross the {what} that is ordered · Wait until it stands")
            } else {
                format!("A {what} there is ordered · Call it off first")
            });
        }
        Ok(())
    }
}

/// Where the goods are set down, and the place that each comes from: by the
/// nearest road that a load gets to.
fn supplied(
    map: &mut Map<'_>,
    t: &Traffic,
    lot: &Lot,
    (id, takes): (&str, &Takes),
    from: Option<Vec<String>>,
) -> Result<(Drop, Vec<String>), String> {
    if from.as_ref().is_some_and(|f| f.len() != takes.goods.len()) {
        return Err("name one place for each of the goods".into());
    }
    let mut why = None;
    for at in roads(map.nav, lot).into_iter().take(MOST_ROADS) {
        map.cost.visits = 0;
        let found = drop(map, t, lot, at).and_then(|drop| {
            map.drops = t.drops();
            map.drops.insert(id.into(), drop);
            let from = match &from {
                Some(from) => from.clone(),
                None => (takes.goods.iter())
                    .map(|a| source(map, t, a, (id, drop.road)))
                    .collect::<Result<_, _>>()?,
            };
            Ok((drop, from))
        });
        match found {
            Ok(found) => return Ok(found),
            Err(e) => why = why.or(Some(e)),
        }
    }
    Err(why.unwrap_or_else(|| "there is no road to bring goods by".into()))
}

/// The point of each road that is nearest to the work, the nearest first.
fn roads(nav: &Navigation, lot: &Lot) -> Vec<DVec2> {
    let mut roads: Vec<(f64, DVec2)> = (nav.roads())
        .filter_map(|(_, road)| {
            (lot.pieces.iter())
                .map(|b| 0.5 * (b.min + b.max))
                .map(|c| (c, routes::closest(c, road)))
                .map(|(c, p)| (c.distance(p), p))
                .min_by(|a, b| a.0.total_cmp(&b.0))
        })
        .collect();
    roads.sort_by(|a, b| a.0.total_cmp(&b.0));
    roads.into_iter().map(|(_, p)| p).collect()
}

/// Beside a road, clear of what will stand there.
fn drop(map: &mut Map<'_>, t: &Traffic, lot: &Lot, at: DVec2) -> Result<Drop, String> {
    let claims = t.claims(t.agents.len());
    match map.stop(Kind::default(), &Place::Ground(at.to_array()), &claims)? {
        End::Beside { road, side } if lot.clear(side, BESIDE) => Ok(Drop { road, side }),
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
        .filter(|p| lot.clear(*p, BY_GATE))
        .collect();
    aims.sort_by(|a, b| (a.distance(drop.side)).total_cmp(&b.distance(drop.side)));
    for aim in aims.into_iter().take(8) {
        map.cost.visits = 0;
        if let Ok(end) = map.stop(Kind::default(), &Place::Ground(aim.to_array()), &claims)
            && end.spot().is_some_and(|p| lot.clear(p, BY_GATE))
        {
            return Ok(end);
        }
    }
    Err("there is no room beside it to work".into())
}

/// The place nearest by road that can spare all of it. Or else one that can
/// spare some, or that keeps or makes it and may have some later.
pub(super) fn source(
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
    let mut places: Vec<_> = (map.nav.paths.iter().filter(|(id, _)| *id != order))
        .filter_map(|(id, door)| Some((known(id)?, door.center.distance(to), id.clone())))
        .collect();
    places.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let name = crate::roles::good(good).map_or(good, |g| &g.name);
    let mut cut_off = None;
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
            Err(why) if why == super::super::TOO_LONG => cut_off = Some(why),
            Err(_) => {
                cut_off.get_or_insert(format!("No road there that {name} can be brought by"));
            }
        }
    }
    best.map(|(.., id)| id).ok_or_else(|| {
        cut_off.unwrap_or(format!(
            "Nobody here keeps or makes {name} and carries it out"
        ))
    })
}

/// Says so if a good lies in a place that keeps it and has no carriers.
pub(super) fn out_of_reach(
    nav: &Navigation,
    t: &Traffic,
    good: &str,
    order: &str,
) -> Result<(), String> {
    let keeps = |id: &str| {
        let role = nav.paths.get(id).map(|door| door.role);
        role.is_some_and(|role| role.entry().keeps.iter().any(|g| g == good))
    };
    let mut lies = (t.supply.iter())
        .flat_map(|board| &board.stock)
        .filter(|bin| bin.good == good && bin.units != 0 && bin.site != order && keeps(&bin.site));
    match lies.find(|bin| t.spares(&bin.site, good).is_none()) {
        Some(bin) => Err(format!(
            "{} {good} lies at {}, and nobody carries from there",
            bin.units, bin.site
        )),
        None => Ok(()),
    }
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
    let lot = (b.open().then(|| lot(stage, b.work.clone(), sim, store))).transpose()?;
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
            settled: true,
            ..Stage::new(nav, header, revision)
        };
        // If the place is not free now, the next look may find it so.
        let _not_yet = find_people(&stage, build, &mut prepared, &people, sim, store);
        return Ok(Update::Held(prepared));
    }
    let edit = Action::from(t.builds()[build].work.clone());
    let before = prepared.clone();
    prepared.must = true;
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
    let (Update::Plots {
        navigation,
        prepared: Some(after),
        ..
    }
    | Update::Site {
        navigation,
        prepared: Some(after),
        ..
    }) = &mut update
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
