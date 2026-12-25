//! Where somebody is when nothing holds them: neither work nor an order, nor
//! a group. That is at home, indoors, or for whoever has no home by the door
//! of the building the data names for it. Everybody in the register has a
//! seat here, and whoever is free walks to their place by themselves.
use super::{
    Agent, Denied, Traffic,
    build::AGAIN,
    walk::{Phase, Place, Walk, Way, Ways},
};
use crate::{Kind, motion::End, people::PersonId};
use glam::{DVec2, DVec3, Vec3Swizzles};
use std::collections::{BTreeMap, BTreeSet};

impl Agent {
    /// Somebody with nothing to do, behind a door.
    pub(super) fn indoors(kind: Kind, house: String, at: DVec2, asked: u64) -> Self {
        // How high the ground is there is asked for once they come out.
        let walk = Walk {
            position: None,
            ..Walk::standing(DVec3::new(at.x, 0., at.y), End::Door(house), asked)
        };
        Self {
            free: true,
            ..Self::loose(kind, Some(walk))
        }
    }

    /// The building somebody on no crew is in.
    pub(super) fn house(&self) -> Option<&str> {
        let walk = self.walk.as_deref().filter(|_| self.lane.is_none())?;
        match walk.here() {
            End::Door(house) if walk.position.is_none() => Some(house),
            _ => None,
        }
    }

    /// Whether nothing holds them, neither work nor an order.
    pub(super) fn at_leisure(&self) -> bool {
        self.free && self.lane.is_none() && self.fallen.is_none()
    }

    /// Whether they are on no crew and at leisure behind a door.
    pub(crate) fn rests_indoors(&self) -> bool {
        self.free && self.house().is_some()
    }
}

impl Traffic {
    /// Whether somebody is inside their own house now, whatever for.
    pub(crate) fn at_home(&self, person: &PersonId) -> bool {
        self.seat(person).is_some_and(|seat| self.is_home(seat))
    }

    pub(super) fn is_home(&self, seat: usize) -> bool {
        let home = self.agents[seat].home.as_deref();
        (self.whereabouts(seat)).is_ok_and(|at| at.is_home(home))
    }

    /// Follow the register: whoever is in it has a seat and lives where it
    /// says, and nobody else has one. Whoever is new here starts indoors, at
    /// home or in the building at `from`, and comes out of there. `door` is
    /// where a building has its door, if it stands, and `houses` whether
    /// people live in it. Whoever is in one that was moved is in it still.
    pub(crate) fn settle_in(
        &mut self,
        folk: BTreeMap<PersonId, (Kind, Option<String>)>,
        gathers: Option<String>,
        from: Option<String>,
        door: impl Fn(&str) -> Option<DVec2>,
        houses: impl Fn(&str) -> bool,
    ) {
        if !self.supply.as_ref().is_some_and(|b| b.right_of_way) {
            return;
        }
        let unknown = |a: &Agent| {
            a.lane.is_none() && a.person.as_ref().is_some_and(|p| !folk.contains_key(p))
        };
        while let Some(seat) = self.agents.iter().position(unknown) {
            self.take_away(seat);
        }
        let mut seated = BTreeSet::new();
        for a in &mut self.agents {
            if let Some(person) = &a.person {
                a.home = folk.get(person).and_then(|(_, home)| home.clone());
                seated.insert(person.clone());
            }
            if let Some(at) = a.house().and_then(&door)
                && let Some(walk) = &mut a.walk
                && walk.phase == Phase::Stands
                && walk.door().xz().distance(at) > 1e-6
            {
                let at = DVec3::new(at.x, 0., at.y);
                walk.way = Walk::standing(at, walk.goal.clone(), walk.asked).way;
                let there = walk.way.leg.forecast.tick;
                (walk.elapsed, walk.until, walk.next) = (there, there, 1);
            }
        }
        let before = self.agents.len();
        for (person, (kind, home)) in folk {
            let house = home
                .as_ref()
                .or(from.as_ref().filter(|_| kind.lives_in_houses()));
            if !seated.contains(&person)
                && let Some((house, at)) = house.and_then(|house| Some((house, door(house)?)))
            {
                let new = Agent::indoors(kind, house.clone(), at, self.tick);
                let person = Some(person);
                self.agents.push(Agent {
                    person,
                    home,
                    ..new
                });
            }
        }
        self.gathers = gathers;
        if self.agents.len() != before {
            self.recount();
        }
        if let Some(board) = &mut self.supply {
            board.house(houses, &self.agents);
        }
        self.follow_needs();
    }

    /// What everybody on their feet asks for where they live.
    pub(crate) fn asked(&self) -> crate::roles::Asked<'_> {
        let mut all = crate::roles::Asked::new();
        let up = self
            .agents
            .iter()
            .filter(|a| a.fallen.is_none() && a.person.is_some());
        for (a, home) in up.filter_map(|a| Some((a, a.home.as_ref()?))) {
            crate::roles::ask(&mut all, home, a.kind, 1);
        }
        all
    }

    /// Nothing holds somebody any more, and they go to their place. Without a
    /// way they stop, and it is looked for again.
    pub(crate) fn set_free(&mut self, seat: usize, ways: &mut impl Ways) {
        self.agents[seat].free = true;
        if self.go_to_place(seat, ways).is_err()
            && let Some(walk) = &mut self.agents[seat].walk
            && walk.phase == Phase::Stands
        {
            walk.barred = true;
        }
    }

    /// Whether somebody on no crew can be told to go to their place. An error
    /// if they are free already.
    pub(crate) fn may_free(&self, seat: usize) -> Result<bool, String> {
        let a = &self.agents[seat];
        if a.free {
            return Err(format!("{} has no work to go to", a.who(seat)));
        }
        // At home they would be taken to have brought it.
        Ok(a.lane.is_none() && self.has_place(a) && self.hands_full(seat).is_none())
    }

    /// Whether there is somewhere they go when nothing holds them.
    pub(super) fn has_place(&self, a: &Agent) -> bool {
        a.home.is_some() || self.gathers_at(a).is_some()
    }

    /// Where somebody without a home stays.
    fn gathers_at<'a>(&'a self, a: &'a Agent) -> Option<&'a str> {
        let theirs = self.gathers.as_deref().filter(|_| a.kind.lives_in_houses());
        theirs.or_else(|| a.house())
    }

    /// Where somebody goes when nothing holds them, if anywhere.
    fn place_of(
        &self,
        seat: usize,
        ways: &mut impl Ways,
    ) -> Result<Option<(Option<Place>, End)>, String> {
        let a = &self.agents[seat];
        if let Some(home) = &a.home {
            return Ok(Some((None, End::Door(home.clone()))));
        }
        let Some(site) = self.gathers_at(a) else {
            return Ok(None);
        };
        let to = Place::Site(site.into());
        let goal = ways.stop(a.kind, &to, &self.claims(seat))?;
        Ok(Some((Some(to), goal)))
    }

    fn go_to_place(&mut self, seat: usize, ways: &mut impl Ways) -> Result<(), Denied> {
        match self.place_of(seat, ways)? {
            Some((to, goal)) => self.head_for(seat, to, goal, ways),
            None => Ok(()),
        }
    }

    /// Whether somebody who is free is neither at their place nor on the way.
    fn strays(&self, a: &Agent) -> bool {
        let Some(walk) = a.walk.as_deref().filter(|_| a.free && a.lane.is_none()) else {
            return false;
        };
        walk.barred
            || match (&a.home, self.gathers_at(a)) {
                (Some(home), _) => !matches!(walk.last_goal(), End::Door(to) if to == home),
                (None, Some(site)) => !matches!(&walk.to, Some(Place::Site(to)) if to == site),
                (None, None) => false,
            }
    }

    /// Whether it is time to look again for the way of somebody who strays.
    pub(crate) fn looks_again(&self) -> bool {
        self.tick.is_multiple_of(AGAIN) && self.agents.iter().any(|a| self.strays(a))
    }

    /// Whether somebody has to be sent to their place, or out of a building
    /// that is gone.
    pub(crate) fn adrift(&self, stands: impl Fn(&str) -> bool) -> bool {
        let lost = |a: &Agent| a.house().is_some_and(|house| !stands(house));
        self.agents.iter().any(|a| lost(a) || self.strays(a))
    }

    /// Everyone who has to goes to their place. Whoever was in a building
    /// that is gone stands where its door was.
    pub(crate) fn disperse(&mut self, stands: impl Fn(&str) -> bool, ways: &mut impl Ways) {
        for seat in 0..self.agents.len() {
            ways.anew();
            let a = &self.agents[seat];
            if a.house().is_some_and(|house| !stands(house)) {
                self.come_out(seat, ways);
            }
            if self.strays(&self.agents[seat]) {
                self.set_free(seat, ways);
            }
        }
    }

    /// Whether somebody stands or walks where an edit left no ground for them.
    /// On the path to a door they are on their way off it.
    pub(super) fn covered(&self, seat: usize, walk: &Walk, ways: &mut impl Ways) -> bool {
        let Some(at) = walk.position.filter(|_| self.agents[seat].at_leisure()) else {
            return false;
        };
        let kind = self.agents[seat].kind;
        // There may be room between the walls, but no way out.
        !walk.by_door() && (ways.within_walls(kind, at.xz()) || !ways.leaves(kind, at.xz()))
    }

    /// Whoever is free holds up no edit, whatever it is: they walk off to the
    /// nearest place that is left to stand on, and go to theirs from there.
    pub(super) fn steps_off(&self, seat: usize, old: &Walk, ways: &mut impl Ways) -> Option<Walk> {
        let a = &self.agents[seat];
        if !a.at_leisure() {
            return None;
        }
        ways.anew();
        let Some(at) = old.position else {
            // Not out of the door yet.
            let End::Door(house) = old.here() else {
                return None;
            };
            let door = old.door().xz();
            let inside = Agent::indoors(a.kind, house.clone(), door, self.tick);
            return inside.walk.map(|walk| *walk);
        };
        let to = self.place_of(seat, ways).ok().flatten().map(|to| to.1);
        // They go straight, past whoever is out by now or is to stand there.
        let mut others = self.claims(seat);
        let out = (0..self.agents.len()).filter(|&who| who != seat);
        let out = out.filter_map(|who| Some(self.agents[who].at()?.xz()));
        others.bodies = out.chain(others.spots.iter().copied()).collect();
        let end = ways
            .off(a.kind, at.xz(), to.as_ref(), &others)
            .or_else(|| {
                others.bodies.clear();
                ways.off(a.kind, at.xz(), to.as_ref(), &others)
            })?;
        let to = ways.ground(end.spot()?).ok()?;
        if to.xz().distance(at.xz()) < 1e-6 {
            // The place they are at is the nearest.
            let barred = true;
            return Some(Walk {
                barred,
                ..Walk::standing(at, end, self.tick)
            });
        }
        Some(Walk {
            position: Some(at),
            barred: true,
            ..Walk::new(
                Phase::Waits,
                [End::Here(at.xz()), end],
                Way::straight([at, to]),
                self.tick,
            )
        })
    }

    fn come_out(&mut self, seat: usize, ways: &mut impl Ways) {
        let a = &self.agents[seat];
        let walk = a.walk.as_deref().expect("behind a door");
        let (person, to) = (a.person.clone().expect("known"), walk.to.clone());
        let door = walk.door().xz();
        // Each has their own spot, or none would ever get past the others.
        let near = Place::Ground(door.to_array());
        let others = self.claims(seat);
        let end = (ways.stop(a.kind, &near, &others).ok())
            .or_else(|| ways.off(a.kind, door, None, &others))
            .unwrap_or(End::Here(door));
        let at = end.spot().unwrap_or(door);
        let at = ways.ground(at).unwrap_or(DVec3::new(at.x, 0., at.y));
        let walk = Walk::standing(at, end, self.tick);
        self.agents[seat].walk = Some(Box::new(walk));
        if self.builds_on(&person).is_some() {
            // Their work looks for somebody else.
            self.drop_work(&person);
            self.agents[seat].free = true;
        } else if let Some(to) = to {
            self.resume(&person, to, ways);
        }
        self.settle_roads();
    }
}
