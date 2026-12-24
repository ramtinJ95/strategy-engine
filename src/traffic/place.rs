//! Where somebody is when nothing holds them: neither work nor an order, nor
//! a group. That is at home, indoors, or for whoever has no home by the door
//! of the building the data names for it. Everybody in the register has a
//! seat here, and whoever is free walks to their place by themselves.
use super::{
    Agent, Traffic,
    build::AGAIN,
    walk::{Phase, Place, Walk, Ways},
};
use crate::{Kind, motion::End, people::PersonId, spatial::Rect};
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

    /// Whether they are on no crew and at leisure behind a door.
    pub(crate) fn rests_indoors(&self) -> bool {
        self.free && self.house().is_some()
    }
}

impl Traffic {
    /// Whether this person is inside their own house now, whatever for.
    pub(crate) fn at_home(&self, person: &PersonId) -> bool {
        self.seat(person).is_some_and(|seat| {
            let a = &self.agents[seat];
            a.home.is_some() && a.at().is_none() && self.inside(seat).ok() == a.home.as_deref()
        })
    }

    /// Follow the register: whoever is in it has a seat and lives where it
    /// says, and nobody else has one. Whoever is new here starts indoors, at
    /// home or where people without one gather, and comes out of there.
    /// `door` is where a building has its door, if it stands.
    pub(crate) fn settle_in(
        &mut self,
        folk: BTreeMap<PersonId, (Kind, Option<String>)>,
        gathers: Option<String>,
        door: impl Fn(&str) -> Option<DVec2>,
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
        }
        let before = self.agents.len();
        for (person, (kind, home)) in folk {
            let house = home
                .as_ref()
                .or(gathers.as_ref().filter(|_| kind.lives_in_houses()));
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
        Ok(a.lane.is_none() && self.has_place(a))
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

    fn go_to_place(&mut self, seat: usize, ways: &mut impl Ways) -> Result<(), String> {
        let a = &self.agents[seat];
        if let Some(home) = &a.home {
            return self.head_for(seat, None, End::Door(home.clone()), ways);
        }
        let Some(site) = self.gathers_at(a) else {
            return Ok(());
        };
        let to = Place::Site(site.into());
        let goal = ways.stop(a.kind, &to, &self.claims(seat))?;
        self.head_for(seat, Some(to), goal, ways)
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

    /// Whoever is free holds up no edit. They stop where they are, or a step
    /// or two off what it puts there, and go to their place from there.
    pub(super) fn lets_go(&self, seat: usize, old: &Walk, ways: &mut impl Ways) -> Option<Walk> {
        const STEP_OFF: f64 = 4.;
        let a = &self.agents[seat];
        if !a.free || a.lane.is_some() {
            return None;
        }
        let Some(at) = old.position else {
            // Not out of the door yet.
            let End::Door(house) = old.here() else {
                return None;
            };
            let door = old.way.leg.point(0.).0.xz();
            let inside = Agent::indoors(a.kind, house.clone(), door, self.tick);
            return inside.walk.map(|walk| *walk);
        };
        let here = at.xz();
        ways.anew();
        let (at, end) = if ways.leaves(a.kind, here) {
            (at, End::Here(here))
        } else {
            let near = Place::Ground(here.to_array());
            let end = ways.stop(a.kind, &near, &self.claims(seat)).ok()?;
            let spot = end.spot().filter(|p| p.distance(here) < STEP_OFF)?;
            (ways.ground(spot).ok()?, end)
        };
        Some(Walk {
            barred: true,
            ..Walk::standing(at, end, self.tick)
        })
    }

    /// A building is here again. Whoever is free and still on its ground is
    /// inside, as if they had never come out.
    pub(crate) fn go_inside(&mut self, house: &str, door: DVec2, ground: Rect) {
        for a in &mut self.agents {
            if a.free && a.lane.is_none() && a.at().is_some_and(|p| ground.contains(p.xz())) {
                a.walk = Agent::indoors(a.kind, house.into(), door, self.tick).walk;
            }
        }
        self.settle_roads();
    }

    fn come_out(&mut self, seat: usize, ways: &mut impl Ways) {
        let a = &self.agents[seat];
        let walk = a.walk.as_deref().expect("behind a door");
        let (person, to) = (a.person.clone().expect("known"), walk.to.clone());
        let door = walk.way.leg.point(0.).0.xz();
        // Each has their own spot, or none would ever get past the others.
        let near = Place::Ground(door.to_array());
        let end = ways.stop(a.kind, &near, &self.claims(seat));
        let end = end.unwrap_or(End::Here(door));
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
