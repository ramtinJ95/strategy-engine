//! The delivery that runs follows an edit of the layout: what came to stand
//! has its part in it, and what an undo takes away has it no more.
use super::{Map, Navigation, Prepared, Profiles, Trial};
use crate::{
    people::{Job, PersonId},
    regions::numbered,
    roles,
    traffic::{
        SupplyPlan, Traffic,
        join::{Joins, Layout, Unjoined},
    },
};
use glam::DVec2;
use std::collections::BTreeSet;

/// What a building is to a delivery: what it does, and whether by a road.
pub(super) fn part(nav: &Navigation, id: &str) -> Option<(crate::Role, bool)> {
    let door = nav.paths.get(id)?;
    Some((door.role, door.road.is_some()))
}

/// Whether an edit gives a building work, or other work than it had.
pub(super) fn comes(was: &Navigation, now: &Navigation, id: &str) -> bool {
    let (was, now) = (part(was, id), part(now, id));
    now.is_some_and(|(role, road)| was.is_none_or(|w| w.0 != role || road && !w.1))
}

/// The work of a layout, by the rule that work starts by.
fn layout(nav: &Navigation, cut: &BTreeSet<[String; 2]>) -> Layout {
    let mut all: Vec<_> = (nav.paths.iter())
        .map(|(id, door)| (id.as_str(), door.role))
        .collect();
    all.sort_by_key(|(id, _)| numbered(id));
    let far = |from: &str, to: &str| {
        let apart = |[a, b]: &[String; 2]| (a == from && b == to) || (a == to && b == from);
        (!cut.iter().any(apart))
            .then(|| nav.far(from, to))
            .flatten()
    };
    Layout {
        // Nobody here has anything for another.
        plan: roles::plan(&all, far).unwrap_or_else(|_| SupplyPlan::nobody()),
        roles: all.iter().map(|&(id, role)| (id.into(), role)).collect(),
        cut: cut.clone(),
    }
}

/// Bring the delivery in line with the layout that comes after `was`.
pub(super) fn follow(
    map: &mut Map<'_>,
    prepared: &mut Option<Prepared>,
    was: &Navigation,
    joins: Joins<'_>,
) -> Result<(), String> {
    let Some(Trial::Traffic(t)) = prepared.as_mut().map(|p| &mut p.trial) else {
        return Ok(());
    };
    // With no crews no work is under way.
    if t.supply.is_none() || t.crews().is_empty() {
        return Ok(());
    }
    let nav = map.nav;
    let mut cut = BTreeSet::new();
    let before = layout(was, &cut);
    let mut ways = Profiles::new(map);
    loop {
        let after = layout(nav, &cut);
        let mut next = t.clone();
        match next.follow_layout(&before, &after, joins, &mut ways) {
            Ok(()) => {
                *t = next;
                return Ok(());
            }
            // The roads say there is one, and no load gets through: they have
            // no work for each other.
            Err(Unjoined::NoWay(pair, _)) if cut.insert(pair.clone()) => {}
            Err(why) => return Err(why.to_string()),
        }
    }
}

impl Map<'_> {
    /// Give the free places of the first crew that looks for people to
    /// whoever is free, the nearest first. Who has which job now.
    pub(super) fn staff(&mut self, t: &mut Traffic) -> Vec<(PersonId, Job)> {
        let mut hired = Vec::new();
        let Some(crew) = t.due_hire() else {
            return hired;
        };
        t.hire_later(crew);
        while let Some(job) = t.vacancy(crew) {
            let at = (self.nav.paths.get(&job.site)).map_or(DVec2::ZERO, |door| door.center);
            let able = |kind: crate::Kind| match job.makes {
                Some(_) => kind.works(),
                None => kind.carries(),
            };
            let idle = super::build::idle(self.nav, t, at, able);
            let found = idle.into_iter().take(8).find_map(|who| {
                self.cost.visits = 0;
                let mut next = t.clone();
                next.employ(&who, &job, None, self).ok()?;
                Some((who, next))
            });
            let Some((who, next)) = found else {
                break;
            };
            *t = next;
            hired.push((who, job));
        }
        self.cost.visits = 0;
        hired
    }
}
