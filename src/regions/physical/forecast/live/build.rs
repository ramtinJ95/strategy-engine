//! Work that was ordered, on the storage owner: what an order comes to on
//! this land, and the edit it ends in. That edit is the one a player makes
//! at once, by the same rules.
use super::{
    super::{PlanCtx, SearchMap},
    Action, Arc, Header, MOST_BUILDINGS, Map, Navigation, Prepared, Profiles, RoomRefusal,
    Simulation, Stage, Store, Trial, Update, barrier, plots, prepare, prepare_layout,
    ways::{APART, AROUND, BY_GATE, CLEAR, around},
};
use crate::{
    Kind,
    barrier::Takes,
    motion::End,
    people::{People, PersonId},
    regions::{
        SHUT_BY, SiteEdit, SitePreview,
        physical::{
            forecast::open::{Spot, beside},
            ground::CELL,
        },
        storage::Plot,
    },
    routes,
    spatial::{Bounds, Rect},
    traffic::{
        Amount, Denied, LOADED_WIDTH, Leg, SupplyMap, Traffic,
        build::{Build, Drop, Job, Ordered, Taken},
        recall::SIDESTEP,
        walk::{Claims, Phase, Place, Ways},
    },
};
use glam::{DVec2, Vec3Swizzles};

/// How much farther off a piece than they have to be somebody works on it.
const REACH: f64 = 0.25;
/// How far off a building somebody has room, whatever its yard sets out by
/// its walls.
const OFF_YARD: f64 = routes::SETBACK + CELL + 0.5 * LOADED_WIDTH;
/// How many places by the work are tried for one that goods can come to.
const MOST_PLACES: usize = 6;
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

#[cfg(feature = "viewer")]
pub(in crate::regions) struct DraftSite {
    pub id: String,
    pub site: crate::Site,
    pub parts: Option<Vec<String>>,
}

fn building_site(work: &Job, nav: &Navigation, seed: u32) -> Result<crate::Site, String> {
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
    nav.new_building(id, seed, *role, (*center).into(), *door, *turn)
}

#[cfg(feature = "viewer")]
pub(in crate::regions) fn draft_sites(
    work: &Job,
    nav: Option<&Navigation>,
    seed: u32,
    mut lookup: impl FnMut(&str) -> Result<Option<crate::Site>, String>,
) -> Result<Vec<DraftSite>, String> {
    match work {
        Job::Repair { id, part } => {
            let mut site = lookup(id)?.ok_or_else(|| format!("no building or wall piece {id}"))?;
            let mut parts = site.mend_part(part)?;
            parts.push(part.clone());
            Ok(vec![DraftSite {
                id: id.clone(),
                site,
                parts: Some(parts),
            }])
        }
        Job::Wall {
            id,
            points,
            openings,
            kit,
            top,
        } => {
            let laid = crate::wall::lay(kit, *top, id, points, openings)?;
            Ok(laid
                .into_iter()
                .map(|(id, site)| DraftSite {
                    id,
                    site,
                    parts: None,
                })
                .collect())
        }
        Job::FitOpening { wall, at } => {
            let tower = lookup(wall)?.ok_or_else(|| format!("no wall piece {wall}"))?;
            let kit = tower
                .barrier
                .as_ref()
                .ok_or_else(|| format!("{wall} is not a wall piece or gate"))?
                .kit;
            let axis = usize::from(f64::from(at[1]) != tower.center.y);
            let site = crate::wall::opening(kit, *at, axis);
            Ok(vec![DraftSite {
                id: wall.clone(),
                site,
                parts: None,
            }])
        }
        Job::Building { id, .. } => {
            let nav = nav.ok_or("package has no navigation section")?;
            let site = building_site(work, nav, seed)?;
            Ok(vec![DraftSite {
                id: id.clone(),
                site,
                parts: None,
            }])
        }
    }
}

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
    /// The pieces that are worked on. The others are only laid anew.
    parts: Vec<Bounds>,
    /// What else has to be free when it stands: the steps.
    ground: Vec<Rect>,
    /// Nobody stands in a gateway.
    gates: Vec<Rect>,
    /// The door path that a building brings.
    path: Vec<DVec2>,
}

/// How far off the pieces of some work nothing of it comes to stand on
/// anybody.
fn off(work: &Job) -> f64 {
    match work {
        Job::Building { .. } => OFF_YARD,
        _ => routes::SETBACK,
    }
}

fn covers(work: &Job, pieces: impl Iterator<Item = Bounds>) -> Vec<Rect> {
    pieces.map(|b| Rect::from(b).expanded(off(work))).collect()
}

impl Lot {
    /// Whether this is off all of it, and this far off a gate.
    fn clear(&self, p: DVec2, gate: f64) -> bool {
        (self.pieces.iter()).all(|b| (p - p.clamp(b.min, b.max)).length() >= self.off())
            && !self.ground.iter().any(|r| r.contains(p))
            && !self.gates.iter().any(|r| r.expanded(gate).contains(p))
            && (self.path.is_empty() || routes::closest(p, &self.path).distance(p) >= BESIDE)
    }

    fn off(&self) -> f64 {
        off(&self.work)
    }

    /// Its ground, as whoever carries a load keeps off it.
    fn shut(&self) -> Vec<Rect> {
        let off = |&b: &Bounds| Rect::from(b).expanded(0.5 * LOADED_WIDTH);
        self.pieces.iter().map(off).collect()
    }

    fn middle(&self) -> DVec2 {
        let b = self.parts.first().expect("work on something");
        0.5 * (b.min + b.max)
    }

    /// Where the worker could stand: beside each part worked on, those on the
    /// side of `toward` first. Where a road leads up to the middle of a side it
    /// is by the ends of that side, and not somewhere along the road.
    fn aims(&self, nav: &Navigation, toward: DVec2) -> Vec<DVec2> {
        let sides = |&b: &Bounds| {
            let [x, z] = (0.5 * (b.max - b.min)).to_array();
            let along = [DVec2::X * x, DVec2::X * x, DVec2::Y * z, DVec2::Y * z];
            beside(b, self.off() + REACH).into_iter().zip(along)
        };
        let mut aims: Vec<_> = (self.parts.iter().flat_map(sides))
            .flat_map(|(p, along)| match nav.road_at(p, CLEAR) {
                Some(_) => vec![p - along, p + along],
                None => vec![p],
            })
            .filter(|p| self.clear(*p, BY_GATE))
            .collect();
        aims.sort_by(|a, b| a.distance(toward).total_cmp(&b.distance(toward)));
        aims
    }
}

/// What the goods for a piece of work come by.
struct Supplied {
    drop: Drop,
    /// Where the worker stands.
    spot: End,
    /// The place each of the goods comes from, and the way.
    from: Vec<(String, Arc<Leg>)>,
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
    let mut ctx = PlanCtx {
        keep_off: map.keep_off_others(stage.header, t, None),
        works: lot.shut(),
        drops: t.drops(),
        stand: Vec::new(),
    };
    let mut search = SearchMap::new(&mut map, &mut ctx);
    let id = t.next_build()?;
    let Supplied { drop, spot, from } =
        supplied(&mut search, t, &lot, (&id, &takes), from.as_deref(), None)?;
    // The ways that settled it are not looked for again.
    let known = from.iter().map(|(place, leg)| {
        let key = (place.clone(), id.clone(), LOADED_WIDTH.to_bits());
        (key, leg.clone())
    });
    let legs = known.collect();
    let from: Vec<_> = from.into_iter().map(|(place, _)| place).collect();
    let ordered = Ordered {
        work: work.clone(),
        takes: takes.clone(),
        from: from.clone(),
        drop,
        spot: spot.clone(),
    };
    let mut ways = Profiles {
        map: &mut search,
        legs,
    };
    t.order_work(ordered, &mut ways)?;
    let build = t.builds().len() - 1;
    let worker = hire(&mut search, t, people, build, worker, &spot)?;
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
    let (mut pieces, mut parts, mut gates) = (Vec::new(), Vec::new(), Vec::new());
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
        parts.extend(pieces.last());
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
        parts,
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
    prepare_layout(&mut look, edit.into(), None, sim, store).map_err(Denied::in_full)?;
    let look = look.preview.expect("looked at");
    let site = look.plan.expect("a building that fits");
    let line = site.entrance().expect("building");
    let piece = site.padded(0.).bounds();
    Ok(Lot {
        takes: site.costs(site.standing_parts())?,
        pieces: vec![piece],
        parts: vec![piece],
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
    fn keep_off_others(&mut self, header: &Header, t: &Traffic, than: Option<&str>) -> Vec<Rect> {
        let mut keep_off = Vec::new();
        let open = (t.builds().iter()).filter(|b| b.open() && than != Some(&*b.id));
        for work in open.map(|b| &b.work) {
            let sites = self.sites_of(header, work).unwrap_or_default();
            let pieces = sites.iter().map(|site| site.padded(0.).bounds());
            keep_off.extend(covers(work, pieces));
        }
        keep_off
    }

    fn sites_of(&mut self, header: &Header, work: &Job) -> Result<Vec<crate::Site>, RoomRefusal> {
        let action = Action::from(work.clone());
        if let Some(edit) = barrier::Edit::of(&action) {
            let planned = self.plan_barriers_classified(header, edit)?;
            return Ok((planned.plots.iter())
                .filter_map(|(_, plot)| plot.as_ref()?.site().cloned())
                .collect());
        }
        Ok(vec![building_site(work, self.nav, header.recipe.seed)?])
    }

    fn has_room(&mut self, header: &Header, work: &Job) -> Result<(), RoomRefusal> {
        let mut sites = self.sites_of(header, work)?;
        let (Job::Building { id, .. }, [site]) = (work, &mut sites[..]) else {
            return Ok(());
        };
        if self.store.has_site(id).map_err(|e| e.to_string())? {
            return Err(format!("{id} is already in use").into());
        }
        self.refit_site_classified(header, id, site, false, None)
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
            return Err(match why {
                RoomRefusal::BlocksApproach(_) => format!(
                    "A door path would cross the {what} that is ordered · Wait until it stands"
                ),
                RoomRefusal::Other(_) => format!("A {what} there is ordered · Call it off first"),
            });
        }
        Ok(())
    }
}

fn supplied(
    search: &mut SearchMap<'_, '_>,
    t: &Traffic,
    lot: &Lot,
    (id, takes): (&str, &Takes),
    named: Option<&[String]>,
    stands: Option<(usize, DVec2)>,
) -> Result<Supplied, String> {
    if named.is_some_and(|f| f.len() != takes.goods.len()) {
        return Err("name one place for each of the goods".into());
    }
    let gait = &crate::kit::villagers::VILLAGERS.gaits.laden;
    let middle = lot.middle();
    let mut sources = Vec::new();
    for (i, a) in takes.goods.iter().enumerate() {
        sources.push(sources_of(
            search.map.nav,
            t,
            a,
            named.map(|n| &n[i]),
            (id, middle),
        )?);
    }
    let toward = match sources.first() {
        Some(places) => search.map.nav.paths[&places[0].id].center,
        None => middle,
    };
    let mut claims = t.claims(stands.map_or(t.agents.len(), |s| s.0));
    search.ctx.drops = t.drops();
    search.ctx.works = lot.shut();
    let nav = search.map.nav;
    let rank = |p: DVec2| {
        let off = |b: &Bounds| p.distance(p.clamp(b.min, b.max)) >= routes::SETBACK + APART;
        let roomy = lot.pieces.iter().all(off) && nav.keeps_free(p, BESIDE + APART, APART);
        lot.clear(p, BESIDE).then_some(u8::from(!roomy))
    };
    let (mut why, mut tight) = (None, None);
    let mut shut: Vec<DVec2> = Vec::new();
    for aim in (stands.into_iter().map(|s| s.1)).chain(lot.aims(nav, toward)) {
        search.map.cost.visits = 0;
        let Some((end, spot)) = stand_by(search, &claims, lot, aim) else {
            continue;
        };
        claims.spots.push(spot);
        let side = search
            .map
            .clearing(gait, spot, &claims, search.ctx.zones(), rank);
        claims.spots.pop();
        let Ok(side) = side else {
            tight.get_or_insert(spot);
            continue;
        };
        let works = &search.ctx.works;
        let mut sees = |q| {
            search
                .map
                .ask_with_works(gait, works, |land, sim| land.sees(sim, q, side))
        };
        if shut.iter().any(|&q| sees(q) == Ok(true)) {
            continue;
        }
        let drop = Drop { side, road: None };
        search.ctx.drops.insert(id.into(), drop);
        search.ctx.stand = t.lasting().chain([spot]).collect();
        let from = (sources.iter().zip(&takes.goods))
            .map(|(places, a)| source(search, places, a, (id, side)))
            .collect::<Result<Vec<_>, _>>();
        match from {
            Ok(from) => {
                return Ok(Supplied {
                    drop,
                    spot: end,
                    from,
                });
            }
            Err(e) if shut.is_empty() => why = Some(e),
            Err(_) => {}
        }
        shut.push(side);
        if shut.len() == MOST_PLACES {
            break;
        }
    }
    Err(match (why, tight) {
        (Some(why), _) => why,
        (_, Some(spot)) => no_room(search, &claims, lot, (spot, BESIDE), "set goods down"),
        _ => no_room(search, &claims, lot, (toward, BY_GATE), "work"),
    })
}

fn no_room(
    search: &mut SearchMap<'_, '_>,
    claims: &Claims,
    lot: &Lot,
    (near, gate): (DVec2, f64),
    what: &str,
) -> String {
    let gait = &crate::kit::villagers::VILLAGERS.gaits.laden;
    let near = lot
        .aims(search.map.nav, near)
        .first()
        .copied()
        .unwrap_or(near);
    let works = &search.ctx.works;
    let bar = (around(near, AROUND).filter(|&p| lot.clear(p, gate))).find_map(|p| {
        match search.map.bar_reason(gait, p, works, true) {
            Ok(None) if !claims.leave(p, APART) => Some("Somebody or their goods are there".into()),
            bar => bar.ok()?,
        }
    });
    let bar = bar.map_or(String::new(), |bar| format!(" · {bar}"));
    format!("No room beside it to {what}{bar}")
}

fn stand_by(
    search: &mut SearchMap<'_, '_>,
    claims: &Claims,
    lot: &Lot,
    aim: DVec2,
) -> Option<(End, DVec2)> {
    let end = (search.stop(Kind::default(), &Place::Ground(aim.to_array()), claims)).ok()?;
    let spot = end.spot().filter(|&p| lot.clear(p, BY_GATE))?;
    Map::off_works(&search.ctx.keep_off, spot).then_some((end, spot))
}

fn spot(search: &mut SearchMap<'_, '_>, t: &Traffic, lot: &Lot, drop: Drop) -> Result<End, String> {
    let gait = &crate::kit::villagers::VILLAGERS.gaits.laden;
    search.ctx.works = lot.shut();
    let mut claims = t.claims(t.agents.len());
    claims.spots.push(drop.side);
    let found = lot
        .aims(search.map.nav, drop.side)
        .into_iter()
        .take(8)
        .find_map(|aim| {
            search.map.cost.visits = 0;
            let (end, at) = stand_by(search, &claims, lot, aim)?;
            let sees = search
                .map
                .ask_with_works(gait, &search.ctx.works, |land, sim| {
                    land.sees(sim, at, drop.side)
                });
            (drop.road.is_some() || sees == Ok(true)).then_some(end)
        });
    found.ok_or_else(|| no_room(search, &claims, lot, (drop.side, BY_GATE), "work"))
}

/// A place that a good may come from.
struct Source {
    /// It cannot spare all of it, and has none to spare.
    class: (bool, bool),
    id: String,
}

/// Every other place that can spare some of a good, or that keeps or makes it
/// and may have some later: the best and nearest first. Only the one that was
/// `named`, if any.
fn sources_of(
    nav: &Navigation,
    t: &Traffic,
    takes: &Amount,
    named: Option<&String>,
    (order, to): (&str, DVec2),
) -> Result<Vec<Source>, String> {
    let good = takes.good.as_str();
    if let Some(id) = named {
        nav.paths
            .get(id)
            .ok_or_else(|| format!("no building {id}"))?;
        let class = (false, false);
        return Ok(vec![Source {
            class,
            id: id.clone(),
        }]);
    }
    let known = |id: &str| {
        let role = nav.paths.get(id)?.role;
        let keeps = role.entry().keeps.iter().any(|g| g == good) || role.employs(Some(good));
        let spare = t.spares(id, good)?;
        (keeps || spare != 0).then_some((spare < takes.units, spare == 0))
    };
    let mut places: Vec<_> = (nav.paths.iter().filter(|(id, _)| *id != order))
        .filter_map(|(id, door)| Some((known(id)?, door.center.distance(to), id)))
        .collect();
    places.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    if places.is_empty() {
        let name = called(good);
        return Err(format!(
            "Nobody here keeps or makes {name} and carries it out"
        ));
    }
    let source = |(class, _, id): (_, _, &String)| Source {
        class,
        id: id.clone(),
    };
    Ok(places.into_iter().map(source).collect())
}

pub(super) fn source_for(
    map: &mut Map<'_>,
    t: &Traffic,
    takes: &Amount,
    to: (&str, DVec2),
) -> Result<String, String> {
    let places = sources_of(map.nav, t, takes, None, to)?;
    let mut ctx = PlanCtx::default();
    let mut search = SearchMap::new(map, &mut ctx);
    Ok(source(&mut search, &places, takes, to)?.0)
}

fn called(good: &str) -> &str {
    crate::roles::good(good).map_or(good, |g| &g.name)
}

fn source(
    search: &mut SearchMap<'_, '_>,
    places: &[Source],
    takes: &Amount,
    (order, to): (&str, DVec2),
) -> Result<(String, Arc<Leg>), String> {
    let mut why = None;
    let mut best: Option<(&Source, Arc<Leg>)> = None;
    for place in places {
        let center = search.map.nav.paths[&place.id].center;
        if (best.as_ref())
            .is_some_and(|(b, leg)| b.class != place.class || leg.length() <= center.distance(to))
        {
            break;
        }
        match Profiles::new(&mut *search).leg(&place.id, order, LOADED_WIDTH) {
            Ok(leg) if best.as_ref().is_none_or(|b| leg.length() < b.1.length()) => {
                best = Some((place, leg));
            }
            Ok(_) => {}
            Err(e) if !search.shut => why = Some(e),
            Err(_) if why.is_none() => {
                let gate = search.map.shuts_off(
                    Spot {
                        road: None,
                        open: Some(to),
                    },
                    &search.ctx.works,
                )?;
                let gate = gate.map_or(String::new(), |id| format!(" · {}{id}", SHUT_BY));
                let name = called(&takes.good).to_lowercase();
                why = Some(format!("No way to bring {name} there{gate}"));
            }
            Err(_) => {}
        }
    }
    let best = best.map(|(place, leg)| (place.id.clone(), leg));
    best.ok_or_else(|| why.expect("a place that was tried"))
}

pub(super) fn outlook(
    stage: &Stage<'_>,
    aimed: &Action,
    carried: Option<Prepared>,
    sim: &mut Simulation,
    store: &mut Store,
) -> Result<Option<crate::regions::GoodsAhead>, String> {
    let (Some(work), Some(mut prepared)) = (aimed.as_job(), carried) else {
        return Ok(None);
    };
    let Ok(t) = traffic(&mut prepared) else {
        return Ok(None);
    };
    let lot = lot(stage, work, sim, store)?;
    let id = t.next_build()?;
    let takes = &lot.takes;
    let mut map = stage.map(sim, store);
    let mut ctx = PlanCtx {
        keep_off: map.keep_off_others(stage.header, t, None),
        works: lot.shut(),
        drops: t.drops(),
        stand: Vec::new(),
    };
    let mut search = SearchMap::new(&mut map, &mut ctx);
    let found = supplied(&mut search, t, &lot, (&id, takes), None, None)?;
    Ok(Some(crate::regions::GoodsAhead {
        at: found.drop.side,
        goods: takes.goods.clone(),
        ways: (found.from.iter())
            .map(|(_, leg)| leg.on_ground(0., leg.length()))
            .collect(),
    }))
}

/// Says so if a good lies in a place that keeps it and has no carriers, and
/// where the rest of it lies that others are to get.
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
    let lies = || {
        let bins = t.supply.iter().flat_map(|board| &board.stock);
        bins.filter(|bin| {
            bin.good == good && bin.units != 0 && bin.site != order && keeps(&bin.site)
        })
    };
    let Some(bin) = lies().find(|bin| t.spares(&bin.site, good).is_none()) else {
        return Ok(());
    };
    let mut why = format!(
        "{} {good} lies at {}, and nobody carries from there",
        bin.units, bin.site
    );
    for bin in lies().filter(|bin| t.spares(&bin.site, good) == Some(0)) {
        why += &format!(". {} at {}: promised to others", bin.units, bin.site);
    }
    Err(why)
}

/// Everyone who is free and can do it, the nearest first.
pub(super) fn idle(
    nav: &Navigation,
    t: &Traffic,
    at: DVec2,
    able: impl Fn(Kind) -> bool,
) -> Vec<PersonId> {
    let mut idle: Vec<_> = (t.agents.iter().enumerate())
        .filter(|(_, a)| a.free && able(a.kind))
        .filter_map(|(seat, a)| {
            let from = match a.at() {
                Some(p) => p.xz(),
                None => nav.paths.get(t.inside(seat).ok()?)?.center,
            };
            Some((from.distance(at), a.person.clone()?))
        })
        .collect();
    idle.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    idle.into_iter().map(|(_, who)| who).collect()
}

fn hire(
    search: &mut SearchMap<'_, '_>,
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
        search.map.cost.visits = 0;
        (t.give_work(build, &id, spot.clone(), search)).map_err(Denied::in_full)?;
        return Ok(Some(id));
    }
    let at = spot.spot().expect("somewhere to stand");
    for who in idle(search.map.nav, t, at, Kind::works).into_iter().take(8) {
        search.map.cost.visits = 0;
        if t.give_work(build, &who, spot.clone(), search).is_ok() {
            return Ok(Some(who));
        }
    }
    Ok(None)
}

fn move_goods(
    stage: &Stage<'_>,
    build: usize,
    prepared: &mut Prepared,
    sim: &mut Simulation,
    store: &mut Store,
) -> Result<(), Denied> {
    let t = traffic(prepared)?;
    let b = t.builds()[build].clone();
    let gait = &crate::kit::villagers::VILLAGERS.gaits.laden;
    if b.drop.road.is_none() && stage.map(sim, store).fits(gait, b.drop.side) {
        t.lay_goods(build, Some(b.drop));
        return Ok(());
    }
    t.lay_goods(build, None);
    let mut next = prepared.clone();
    let lot = lot(stage, b.work, sim, store)?;
    let mut map = stage.map(sim, store);
    map.owners = (*next.owners).clone();
    let t = traffic(&mut next)?;
    let mut ctx = PlanCtx {
        keep_off: map.keep_off_others(stage.header, t, Some(&b.id)),
        works: lot.shut(),
        drops: t.drops(),
        stand: Vec::new(),
    };
    {
        let mut search = SearchMap::new(&mut map, &mut ctx);
        let seat = b.worker.as_ref().and_then(|p| t.seat(p));
        let (what, stands) = ((&*b.id, &b.takes), seat.map(|seat| (seat, b.spot)));
        let found = supplied(&mut search, t, &lot, what, Some(&b.from), stands)?;
        t.lay_goods(build, Some(found.drop));
        t.work_from(build, found.spot, &mut search)?;
    }
    next.must = true;
    let mut report = crate::closure::RoadClosure::new(b.id, false);
    let mut next = Some(next);
    super::migrate(&mut map, &mut next, &mut report, stage.nav, None, None)?;
    if let Some(no) = report.stranded.into_iter().next() {
        return Err(no.error);
    }
    *prepared = next.expect("the same delivery");
    Ok(())
}

fn step_off(
    stage: &Stage<'_>,
    build: usize,
    t: &mut Traffic,
    sim: &mut Simulation,
    store: &mut Store,
) -> Result<(), String> {
    let b = &t.builds()[build];
    let Some(seat) = b.worker.as_ref().and_then(|p| t.seat(p)) else {
        return Ok(());
    };
    let lot = lot(stage, b.work.clone(), sim, store)?;
    let a = &t.agents[seat];
    let stands = (a.walk.as_ref()).is_some_and(|w| w.phase == Phase::Stands);
    let at = a.at().filter(|_| stands).map(|p| p.xz());
    let mut areas = (lot.pieces.iter()).map(|&b| Rect::from(b).expanded(lot.off()));
    if let Some((at, area)) = at.and_then(|at| Some((at, areas.find(|a| a.contains(at))?))) {
        stage.map(sim, store).sends_off(t, seat, at, area);
    }
    Ok(())
}

fn find_worker(
    stage: &Stage<'_>,
    build: usize,
    prepared: &mut Prepared,
    people: &People,
    sim: &mut Simulation,
    store: &mut Store,
) -> Result<(), String> {
    let owners = (*prepared.owners).clone();
    let t = traffic(prepared)?;
    let b = t.builds()[build].clone();
    if b.worker.is_some() || idle(stage.nav, t, b.spot, Kind::works).is_empty() {
        return Ok(());
    }
    let lot = lot(stage, b.work.clone(), sim, store)?;
    let mut map = stage.map(sim, store);
    map.owners = owners;
    let mut ctx = PlanCtx {
        keep_off: map.keep_off_others(stage.header, t, Some(&b.id)),
        works: lot.shut(),
        ..PlanCtx::default()
    };
    let mut search = SearchMap::new(&mut map, &mut ctx);
    let spot = spot(&mut search, t, &lot, b.drop)?;
    hire(&mut search, t, people, build, None, &spot)?;
    prepared.owners = map.owners.into();
    Ok(())
}

fn propagate_system_error(sim: &mut Simulation, revision: i64, err: &str) -> Result<(), String> {
    if sim.revision != revision {
        return Err("stale physical read".into());
    }
    sim.go_on()?;
    if matches!(
        err,
        "stale physical read"
            | "stale layout edit"
            | "forecast exceeds page budget"
            | crate::regions::GAVE_WAY
    ) {
        return Err(err.to_owned());
    }
    Ok(())
}

pub(in crate::regions) fn stand(
    build: usize,
    mut prepared: Prepared,
    sim: &mut Simulation,
    store: &mut Store,
    nav: &Arc<Navigation>,
    header: &Header,
    revision: i64,
) -> Result<Update, String> {
    if sim.revision != revision {
        return Err("stale physical read".into());
    }
    sim.go_on()?;
    let people = (prepared.hired.take()).expect("everyone here comes along");
    let Trial::Traffic(t) = &prepared.trial else {
        unreachable!("a delivery with work")
    };
    if t.due_build() != Some(build) {
        let stage = Stage {
            settled: true,
            ..Stage::new(nav, header, revision)
        };
        let Trial::Traffic(t) = &mut prepared.trial else {
            unreachable!("a delivery with work")
        };
        t.look_later(build);
        if t.cut_off(&t.builds()[build]) {
            super::super::Closed::keep(&mut sim.closed, nav, revision);
            if let Err(err) = move_goods(&stage, build, &mut prepared, sim, store) {
                propagate_system_error(sim, revision, &err.in_full())?;
            }
        }
        if let Err(err) = find_worker(&stage, build, &mut prepared, &people, sim, store) {
            propagate_system_error(sim, revision, &err)?;
        }
        return Ok(Update::Held(prepared));
    }
    let edit = Action::from(t.builds()[build].work.clone());
    let before = prepared.clone();
    prepared.must = true;
    let made = prepare(edit, Some(prepared), sim, store, nav, header, revision);
    let mut update = match made {
        Ok(update) => update,
        Err(why) => {
            propagate_system_error(sim, revision, &why)?;
            let mut held = before;
            let Trial::Traffic(t) = &mut held.trial else {
                unreachable!("a delivery with work")
            };
            t.hold_build(build, why);
            let stage = Stage {
                settled: true,
                ..Stage::new(nav, header, revision)
            };
            if let Err(err) = step_off(&stage, build, t, sim, store) {
                propagate_system_error(sim, revision, &err)?;
            }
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
