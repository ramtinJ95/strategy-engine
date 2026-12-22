//! Walls and openings in the streamed valley. A line is laid, fitted or
//! taken down by the resident wall rules on a candidate world holding the
//! live roads and every site near the line; the pieces that changed become
//! one plot edit. The streamed ground adds what the candidate cannot see:
//! water, the graded bench, dug beds and the fixed door paths.
use super::{
    Action, Arc, Footing, Header, Map, Plot, check_point, owner,
    plots::{Planned, Plots},
};
use crate::motion::Reads;
use glam::DVec2;
use std::collections::BTreeMap;

/// The longest arm plus a tower and a parcel: every piece of a line lies
/// this close to its tower.
const LINE_REACH: f64 = 82. + 8.;
/// Neighbours the resident rules weigh against a piece.
const NEIGHBOURS: f64 = 28.;

/// A piece's suffix after its tower id, as `World::wall` names them:
/// `a1`, `b2`, `gate1`. Ids may hold hyphens of their own.
fn piece_suffix(suffix: &str) -> bool {
    let digits = suffix
        .strip_prefix("gate")
        .or_else(|| suffix.strip_prefix(['a', 'b']))
        .unwrap_or("");
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// The line a piece belongs to: the id of its tower.
fn root(id: &str) -> &str {
    match id.rsplit_once('-') {
        Some((root, suffix)) if piece_suffix(suffix) => root,
        _ => id,
    }
}

fn in_line(root: &str, id: &str) -> bool {
    id == root
        || id
            .strip_prefix(root)
            .and_then(|rest| rest.strip_prefix('-'))
            .is_some_and(piece_suffix)
}

fn same_piece(a: &crate::Site, b: &crate::Site) -> bool {
    a.center == b.center
        && a.size == b.size
        && a.piece() == b.piece()
        && a.gate_closed() == b.gate_closed()
}

impl Map<'_> {
    /// Where a standing site is now, from its region page.
    fn standing(&mut self, id: &str) -> Result<crate::Site, String> {
        let key = self
            .store
            .site_owner(id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("no wall piece {id}"))?;
        let (_, site) = self
            .page(key)?
            .sites
            .iter()
            .find(|(name, _)| name == id)
            .ok_or_else(|| format!("no wall piece {id}"))?;
        if !site.defence() {
            return Err(format!("{id} is not a wall piece or gate"));
        }
        Ok(site.plan.clone())
    }

    /// The resident layout around a box: live roads, the graded plan and
    /// every loaded site that stands within reach of it.
    fn candidate(&mut self, header: &Header, lo: DVec2, hi: DVec2) -> Result<crate::World, String> {
        let relief = header.relief();
        let mut world = crate::World {
            roads: self.nav.layout(),
            ..Default::default()
        };
        world.on_graded_plan(relief, self.nav.bench(header.recipe, relief));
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

    /// Lay, fit or take down pieces on a candidate and return the plots
    /// that changed. Nothing is staged here.
    pub(super) fn plan_barriers(
        &mut self,
        header: &Header,
        action: &Action,
    ) -> Result<Planned, String> {
        let side = self.sim.side;
        let (id, line, lo, hi) = match action {
            Action::Wall { id, points, .. } => {
                crate::validate_id(id)?;
                let ps = points.map(|p| glam::IVec2::from(p).as_dvec2());
                let lo = ps.into_iter().reduce(DVec2::min).expect("three points");
                let hi = ps.into_iter().reduce(DVec2::max).expect("three points");
                for p in [lo, hi] {
                    check_point(side, p)?;
                }
                (id.clone(), id.clone(), lo, hi)
            }
            Action::FitOpening { wall: id, .. } | Action::RemoveBarrier { id, .. } => {
                let line = root(id).to_owned();
                let tower = self.standing(&line).or_else(|_| self.standing(id))?;
                let reach = DVec2::splat(LINE_REACH);
                (id.clone(), line, tower.center - reach, tower.center + reach)
            }
            _ => unreachable!("not a wall edit"),
        };
        let mut world = self.candidate(header, lo, hi)?;
        let before: BTreeMap<String, crate::Site> = world
            .sites
            .iter()
            .filter(|(name, site)| site.defence() && in_line(&line, name))
            .map(|(name, site)| (name.clone(), site.plan.clone()))
            .collect();
        match action {
            Action::Wall {
                points,
                openings,
                kit,
                top,
                ..
            } => {
                if !before.is_empty() || self.store.has_site(&id).map_err(|e| e.to_string())? {
                    return Err(format!("{id} is already in use"));
                }
                world.wall(kit, *top, id.clone(), *points, openings)?;
            }
            Action::FitOpening { wall, at } => {
                world.fit_opening(wall, *at)?;
            }
            Action::RemoveBarrier { id, line: whole } => {
                if !before.contains_key(id) {
                    return Err(format!("no wall piece {id}"));
                }
                let ids: Vec<&String> = before
                    .keys()
                    .filter(|name| if *whole { true } else { *name == id })
                    .collect();
                if let Some(gate) = ids.iter().find(|name| before[**name].gate_closed()) {
                    return Err(format!("open {gate} before taking it down"));
                }
                for name in ids {
                    world.sites.remove(name);
                }
            }
            _ => unreachable!("not a wall edit"),
        }
        let after: BTreeMap<&String, &crate::Site> = world
            .sites
            .iter()
            .filter(|(name, site)| site.defence() && in_line(&line, name))
            .map(|(name, site)| (name, &site.plan))
            .collect();
        let mut plots: Plots = Vec::new();
        let (mut added, mut removed) = (Vec::new(), Vec::new());
        let mut gates = self.nav.gates.clone();
        for name in before.keys().chain(after.keys().copied()) {
            if plots.iter().any(|(done, _)| done == name) {
                continue;
            }
            let baked = self.store.baked_owner(name).map_err(|e| e.to_string())?;
            let plot = match (before.get(name), after.get(name)) {
                (Some(old), Some(new)) if same_piece(old, new) => continue,
                (old, Some(new)) => {
                    if old.is_none() && self.taken(name)? {
                        return Err(format!("{name} is already in use"));
                    }
                    self.check_ground(header, name, new)?;
                    if new.gate() {
                        gates.insert(name.clone(), Arc::new((*new).clone()));
                    } else {
                        gates.remove(name);
                    }
                    added.push(name.clone());
                    Some(Plot::barrier(name, (*new).clone(), baked))
                }
                (Some(_), None) => {
                    gates.remove(name);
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
            id,
            plots,
            gates,
            added,
            removed,
        })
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

    /// What the candidate world cannot judge: the streamed ground under a
    /// piece and the door paths fixed when the package was baked.
    fn check_ground(
        &mut self,
        header: &Header,
        id: &str,
        site: &crate::Site,
    ) -> Result<(), String> {
        let parcel = site.parcel(0.);
        for p in [parcel.min, parcel.max] {
            check_point(self.sim.side, p)?;
        }
        let relief = header.relief();
        if relief.conflicts(site, self.nav.bench(header.recipe, relief)) {
            return Err(format!(
                "{id} needs level ground: walls stand only on the graded bench"
            ));
        }
        if (&mut *self).wet(site.center, site.center, site.size)? {
            return Err(format!("{id} would enter the river"));
        }
        for footing in Footing::site(id, site) {
            self.on_dug(header, &format!("wall piece {id}"), footing)?;
        }
        for (other, _, _, path) in self.nav.paths() {
            if path.is_some_and(|p| site.obstructs(p, crate::routes::PATH_RADIUS)) {
                return Err(format!("{id} would block the approach to {other}"));
            }
        }
        Ok(())
    }
}
