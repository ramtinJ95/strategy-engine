//! The delivery that runs follows an edit of the layout: what came to stand
//! has its part in it, and what an undo takes away has it no more.
use super::{Map, Navigation, Profiles};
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

/// Bring the delivery in line with the layout that comes after `was`.
pub(super) fn follow(
    ways: &mut Profiles<'_, Map<'_>>,
    t: &mut Traffic,
    was: &Navigation,
    joins: Joins<'_>,
) -> Result<(), String> {
    if !t.has_work() {
        return Ok(());
    }
    let nav = ways.map.nav;
    // Who lives where is settled once the edit stands. Whoever moves in asks
    // from the start.
    let live = t.asked();
    let mut lives = live.clone();
    if !(was.houses(joins.id) == Some(true) && nav.houses(joins.id) == Some(true)) {
        lives.retain(|(home, _), _| *home != joins.id);
        roles::ask(&mut lives, joins.id, crate::Kind::default(), joins.people);
    }
    let mut cut = BTreeSet::<[String; 2]>::new();
    loop {
        // The roads say there is a way between two, and no load gets through:
        // they have no work for each other.
        let far = |nav: &Navigation, from: &str, to: &str| {
            let apart = |[a, b]: &[String; 2]| (a == from && b == to) || (a == to && b == from);
            let joined = !cut.iter().any(apart);
            joined.then(|| nav.far(from, to)).flatten()
        };
        let layout = |nav: &Navigation, people: &roles::Asked| {
            let all = roles(nav);
            let plan = roles::plan(&all, people, |from, to| far(nav, from, to));
            Layout {
                // Nobody here has anything for another.
                plan: plan.unwrap_or_else(|_| SupplyPlan::nobody()),
                roles: all.iter().map(|&(id, role)| (id.into(), role)).collect(),
            }
        };
        let share = |left: &_| roles::orders(&roles(nav), &lives, |a, b| far(nav, a, b), left);
        let mut next = t.clone();
        match next.follow_layout(
            &layout(was, &live),
            &layout(nav, &lives),
            joins,
            share,
            ways,
        ) {
            Ok(()) => {
                *t = next;
                return Ok(());
            }
            Err(Unjoined::NoWay(pair)) if !cut.contains(&pair) => {
                cut.insert(pair);
            }
            Err(why) => return Err(why.to_string()),
        }
    }
}

/// What each building does, in the order that work starts by.
fn roles(nav: &Navigation) -> Vec<(&str, crate::Role)> {
    let doors = nav.paths.iter();
    let mut all: Vec<_> = doors.map(|(id, door)| (id.as_str(), door.role)).collect();
    all.sort_by_key(|(id, _)| numbered(id));
    all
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
