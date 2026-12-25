//! Walls and openings in the streamed valley. A line is laid, fitted or
//! taken down by the resident wall rules on a candidate world holding the
//! live roads and every site near the line; the pieces that changed become
//! one plot edit. The streamed ground adds what the candidate cannot see:
//! water, slopes, retaining walls, dug beds and the fixed door paths.
use super::{
    Action, Arc, DoorPath, Footing, Header, Map, Plot, RoomRefusal, check_point, owner,
    plots::{Planned, Plots},
};
use crate::{
    barrier::seat::Seat, motion::Reads, network::Routing, regions::WallEdit, terrain::stands_clear,
    wall::line_of,
};
use glam::DVec2;
use std::collections::{BTreeMap, BTreeSet};

/// The longest arm plus a tower and a parcel: every piece of a line lies
/// this close to its tower.
const LINE_REACH: f64 = 82. + 8.;
/// Neighbours the resident rules weigh against a piece.
const NEIGHBOURS: f64 = 28.;

/// One wall edit, whether it is being made or only looked at.
#[derive(Clone, Copy)]
pub(super) enum Edit<'a> {
    Lay {
        id: &'a str,
        /// An end, the tower and, unless only looked at, the other end.
        points: &'a [[i32; 2]],
        openings: &'a [[i32; 2]],
        kit: &'a str,
        top: Option<crate::barrier::Top>,
    },
    Fit {
        wall: &'a str,
        at: [i32; 2],
    },
    Remove {
        id: &'a str,
        line: bool,
    },
    Break {
        id: &'a str,
        part: &'a str,
    },
    Repair {
        id: &'a str,
        part: &'a str,
    },
}

impl<'a> Edit<'a> {
    pub(super) fn of(action: &'a Action) -> Option<Self> {
        Some(match action {
            Action::Wall {
                id,
                points,
                openings,
                kit,
                top,
            } => Self::Lay {
                id,
                points,
                openings,
                kit,
                top: *top,
            },
            Action::FitOpening { wall, at } => Self::Fit { wall, at: *at },
            Action::RemoveBarrier { id, line } => Self::Remove { id, line: *line },
            Action::Break { id, part } => Self::Break { id, part },
            Action::Repair { id, part } => Self::Repair { id, part },
            _ => return None,
        })
    }
}

impl<'a> From<&'a WallEdit> for Edit<'a> {
    fn from(edit: &'a WallEdit) -> Self {
        match edit {
            WallEdit::Wall {
                id,
                points,
                openings,
                kit,
                top,
            } => Self::Lay {
                id,
                points,
                openings,
                kit,
                top: *top,
            },
            WallEdit::FitOpening { wall, at } => Self::Fit { wall, at: *at },
            WallEdit::Break { id, part } => Self::Break { id, part },
        }
    }
}

fn same_piece(a: &crate::Site, b: &crate::Site) -> bool {
    a.center == b.center
        && a.size == b.size
        && a.piece() == b.piece()
        && a.gate_closed() == b.gate_closed()
        && a.broken == b.broken
}

fn blocks_road_approach(world: &crate::World, pieces: &[(String, crate::Site)]) -> bool {
    let mut probe = world.clone();
    for (name, site) in pieces {
        if probe.sites.contains_key(name) {
            return false;
        }
        let Ok(placed) = probe.replacement(name, site.clone()) else {
            return false;
        };
        probe.sites.insert(name.clone(), placed);
    }
    let bare = world.snapshot();
    let with = probe.snapshot();
    probe.sites.iter().any(|(name, site)| {
        !site.defence()
            && with.paths.get(name.as_str()).is_some_and(Option::is_none)
            && (bare.connection(name.as_str()).is_some() || !site.disconnected)
    })
}

impl Map<'_> {
    /// Any site as it is now, from its region page.
    pub(super) fn site(&mut self, id: &str) -> Result<Option<crate::Site>, String> {
        let Some(key) = self.store.site_owner(id).map_err(|e| e.to_string())? else {
            return Ok(None);
        };
        let sites = &self.page(key)?.sites;
        let found = sites.iter().find(|(name, _)| name == id);
        Ok(found.map(|(_, site)| site.plan.clone()))
    }

    /// A standing piece of a line.
    fn standing(&mut self, id: &str) -> Result<crate::Site, String> {
        let site = (self.site(id)?).ok_or_else(|| format!("no wall piece {id}"))?;
        if !site.defence() {
            return Err(format!("{id} is not a wall piece or gate"));
        }
        Ok(site)
    }

    /// The resident layout around a box: live roads, the graded plan and
    /// every loaded site that stands within reach of it.
    fn candidate(&mut self, header: &Header, lo: DVec2, hi: DVec2) -> Result<crate::World, String> {
        let relief = header.relief();
        // The same live roads, decks and graded bench a building is judged on.
        let mut world = self.edit_world();
        world.graded = Some((relief, self.nav.bench));
        let side = self.sim.side;
        let [x0, z0] = owner(side, lo - NEIGHBOURS);
        let [x1, z1] = owner(side, hi + NEIGHBOURS);
        for x in x0..=x1 {
            for z in z0..=z1 {
                for (name, site) in &self.page([x, z])?.sites {
                    let c = site.center;
                    if c.cmpge(lo - NEIGHBOURS).all() && c.cmple(hi + NEIGHBOURS).all() {
                        world.sites.insert(name.clone(), site.clone());
                    }
                }
            }
        }
        Ok(world)
    }

    pub(super) fn plan_barriers(
        &mut self,
        header: &Header,
        edit: Edit<'_>,
    ) -> Result<Planned, String> {
        self.plan_barriers_classified(header, edit)
            .map_err(RoomRefusal::into_string)
    }

    pub(super) fn plan_barriers_classified(
        &mut self,
        header: &Header,
        edit: Edit<'_>,
    ) -> Result<Planned, RoomRefusal> {
        match edit {
            Edit::Break { id, part } => {
                return self.plan_damage(id, part, false).map_err(Into::into);
            }
            Edit::Repair { id, part } => {
                return self.plan_damage(id, part, true).map_err(Into::into);
            }
            _ => {}
        }
        let side = self.sim.side;
        let (id, line, lo, hi) = match edit {
            Edit::Lay { id, points, .. } => {
                crate::validate_id(id)?;
                let ps = points.iter().map(|&p| glam::IVec2::from(p).as_dvec2());
                let lo = ps.clone().reduce(DVec2::min).ok_or("a wall needs points")?;
                let hi = ps.reduce(DVec2::max).expect("a point");
                for p in [lo, hi] {
                    check_point(side, p)?;
                }
                (id, id, lo, hi)
            }
            Edit::Fit { wall: id, .. } | Edit::Remove { id, .. } => {
                let line = line_of(id).0;
                let tower = self.standing(line).or_else(|_| self.standing(id))?;
                let reach = DVec2::splat(LINE_REACH);
                (id, line, tower.center - reach, tower.center + reach)
            }
            Edit::Break { .. } | Edit::Repair { .. } => unreachable!("planned above"),
        };
        let mut world = self.candidate(header, lo, hi)?;
        let before: BTreeMap<String, crate::Site> = world
            .sites
            .iter()
            .filter(|(name, site)| site.defence() && line_of(name).0 == line)
            .map(|(name, site)| (name.clone(), site.plan.clone()))
            .collect();
        match edit {
            Edit::Lay {
                points,
                openings,
                kit,
                top,
                ..
            } => {
                if !before.is_empty() || self.store.has_site(id).map_err(|e| e.to_string())? {
                    return Err(format!("{id} is already in use").into());
                }
                if let &[at] = points {
                    let post = crate::wall::post(kit, at)?;
                    world.check_plot(id, &post)?;
                    self.check_ground_classified(header, id, &post)?;
                    return Ok(Planned::nothing(id, &self.nav.passages));
                }
                if let Err(why) = world.wall(kit, top, id.into(), points, openings) {
                    let blocks = crate::wall::lay(kit, top, id, points, openings)
                        .is_ok_and(|pieces| blocks_road_approach(&world, &pieces));
                    return Err(if blocks {
                        RoomRefusal::BlocksApproach(why)
                    } else {
                        RoomRefusal::Other(why)
                    });
                }
            }
            Edit::Fit { wall, at } => {
                world.fit_opening(wall, at)?;
            }
            Edit::Remove { id, line: whole } => {
                if !before.contains_key(id) {
                    return Err(format!("no wall piece {id}").into());
                }
                let ids: Vec<&String> = before.keys().filter(|name| whole || *name == id).collect();
                if let Some(gate) = ids.iter().find(|name| before[**name].gate_closed()) {
                    return Err(format!("open {gate} before taking it down").into());
                }
                for name in ids {
                    world.sites.remove(name);
                }
            }
            Edit::Break { .. } | Edit::Repair { .. } => unreachable!("planned above"),
        }
        let after: BTreeMap<&String, &crate::Site> = world
            .sites
            .iter()
            .filter(|(name, site)| site.defence() && line_of(name).0 == line)
            .map(|(name, site)| (name, &site.plan))
            .collect();
        let mut plots: Plots = Vec::new();
        let (mut added, mut removed) = (Vec::new(), Vec::new());
        let mut passages = self.nav.passages.clone();
        for name in before.keys().chain(after.keys().copied()) {
            if plots.iter().any(|(done, _)| done == name) {
                continue;
            }
            let baked = self.store.baked_owner(name).map_err(|e| e.to_string())?;
            let plot = match (before.get(name), after.get(name)) {
                (Some(old), Some(new)) if same_piece(old, new) => continue,
                (old, Some(new)) => {
                    if old.is_none() && self.taken(name)? {
                        return Err(format!("{name} is already in use").into());
                    }
                    self.check_ground_classified(header, name, new)?;
                    if new.gate() || !new.broken.is_empty() {
                        passages.insert(name.clone(), Arc::new((*new).clone()));
                    } else {
                        passages.remove(name);
                    }
                    added.push(name.clone());
                    Some(Plot::barrier(name, (*new).clone(), baked))
                }
                (Some(_), None) => {
                    passages.remove(name);
                    removed.push(name.clone());
                    baked.map(|_| Plot::Vacant)
                }
                (None, None) => unreachable!("listed piece"),
            };
            plots.push((name.clone(), plot));
        }
        if plots.is_empty() {
            return Err("the wall would not change".into());
        }
        Ok(Planned {
            id: id.into(),
            plots,
            passages,
            added,
            removed,
            broken: None,
            prop: None,
        })
    }

    /// Take one part out of a wall piece or a building, or put it back. The
    /// plot stays; what rests on the part comes down or goes up with it.
    fn plan_damage(&mut self, id: &str, part: &str, mend: bool) -> Result<Planned, String> {
        if crate::dressing::is_prop(id) {
            if mend {
                return Err("nobody repairs what is set out in a yard yet".into());
            }
            return self.plan_prop_break(id, part);
        }
        let mut site = (self.site(id)?).ok_or_else(|| format!("no building or wall piece {id}"))?;
        let whole = site.clone();
        let mut dropped = if mend {
            site.mend_part(part)?
        } else {
            site.break_part(part)?
        };
        if site.door.is_some() && !mend {
            let yard = self.yard(owner(self.sim.side, site.center))?;
            let yard = yard.iter().map(|(id, prop)| (id, prop));
            dropped.extend(crate::dressing::dropped(id, [&whole, &site], yard));
        }
        let baked = self.store.baked_owner(id).map_err(|e| e.to_string())?;
        let mut passages = self.nav.passages.clone();
        if site.gate() || !site.broken.is_empty() {
            passages.insert(id.into(), Arc::new(site.clone()));
        } else {
            passages.remove(id);
        }
        let plot = if site.defence() {
            Plot::barrier(id, site, baked)
        } else {
            // It keeps the foundation it stands on.
            let base = match self.store.plots.get(id) {
                Some(Plot::Building { foundation, .. }) => foundation.clone(),
                _ => None,
            };
            Plot::building(id, site, baked, base)
        };
        Ok(Planned {
            id: id.into(),
            plots: vec![(id.into(), Some(plot))],
            passages,
            added: Vec::new(),
            removed: Vec::new(),
            broken: Some(super::Broken {
                part: part.into(),
                dropped,
                mended: mend,
            }),
            prop: None,
        })
    }

    /// Take one part out of a prop. Its place follows from the layout, so
    /// only what is broken of it is new.
    fn plan_prop_break(&mut self, id: &str, part: &str) -> Result<Planned, String> {
        let site = (self.prop(id)?).ok_or_else(|| crate::dressing::unknown(id))?;
        let (dropped, broken) = crate::dressing::break_part(&site, part)?;
        let mut planned = Planned::nothing(id, &self.nav.passages);
        planned.prop = Some((id.into(), broken));
        planned.broken = Some(super::Broken {
            part: part.into(),
            dropped,
            mended: false,
        });
        Ok(planned)
    }

    /// A prop where the layout puts it, if it does.
    pub(super) fn prop(&mut self, id: &str) -> Result<Option<crate::Site>, String> {
        let keys = match crate::dressing::host(id) {
            Some(host) => Vec::from_iter(self.store.site_owner(host).map_err(|e| e.to_string())?),
            None => {
                let clear = self.nav.clearance();
                let keys = clear.public().map(|(at, _)| owner(self.sim.side, at));
                BTreeSet::from_iter(keys).into_iter().collect()
            }
        };
        for key in keys {
            if let Some((_, site)) = self.yard(key)?.iter().find(|(name, _)| name == id) {
                return Ok(Some(site.plan.clone()));
            }
        }
        Ok(None)
    }

    /// Whether a new piece's id names anything else: a site anywhere in
    /// the package, even unloaded, or a road. Only a piece of a wall taken
    /// down earlier leaves its id free.
    fn taken(&self, id: &str) -> Result<bool, String> {
        let site = match self.store.plots.get(id) {
            Some(Plot::Vacant) => !self.store.baked_defence(id).map_err(|e| e.to_string())?,
            Some(_) => true,
            None => self.store.has_site(id).map_err(|e| e.to_string())?,
        };
        Ok(site || self.nav.roads().any(|(name, _)| name == id))
    }

    fn check_ground_classified(
        &mut self,
        header: &Header,
        id: &str,
        site: &crate::Site,
    ) -> Result<(), RoomRefusal> {
        let parcel = site.parcel(0.);
        for p in parcel.corners() {
            check_point(self.sim.side, p)?;
        }
        let relief = header.relief();
        if relief.conflicts(site, self.nav.bench) {
            return Err(format!("{id} needs level ground: its kit takes no slope").into());
        }
        if let Some(seat) = Seat::on(site, |p| self.height(p))? {
            seat.check(id, site)?;
        }
        let walls = match self.nav.bench {
            Some(b) if b.step_within(12., site.center) => b.retained(|p| self.height(p))?,
            _ => Vec::new(),
        };
        stands_clear(id, site, &walls, self.decks())?;
        if (&mut *self).wet(site.center, site.center, site.size)? {
            return Err(format!("{id} would enter the river").into());
        }
        for footing in Footing::site(id, site) {
            self.on_dug(header, &format!("wall piece {id}"), footing)?;
        }
        for (other, _, _, path) in self.nav.paths() {
            if path.is_some_and(|p| site.obstructs(p, crate::routes::PATH_RADIUS)) {
                return Err(RoomRefusal::BlocksApproach(format!(
                    "{id} would block the approach to {other}"
                )));
            }
        }
        Ok(())
    }

    /// The door paths these pieces would stand on, and the roads they
    /// would cut without a gate.
    pub(super) fn cut_off(&self, pieces: &[(String, crate::Site)]) -> (Vec<DoorPath>, Vec<String>) {
        let doors = self
            .nav
            .paths()
            .filter_map(|(id, _, _, path)| {
                let path = path?;
                pieces
                    .iter()
                    .any(|(_, site)| site.obstructs(path, crate::routes::PATH_RADIUS))
                    .then(|| DoorPath {
                        id: id.into(),
                        path: path.to_vec(),
                        blocked: true,
                    })
            })
            .collect();
        let roads = self
            .nav
            .roads()
            .filter(|(_, road)| pieces.iter().any(|(_, site)| site.crosses(road)))
            .map(|(id, _)| id.into())
            .collect();
        (doors, roads)
    }
}
