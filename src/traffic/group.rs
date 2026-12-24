//! One order for several people. Everyone does what the same order alone
//! would have them do, and the group is no more than a number they share
//! until they are ordered alone, stand down or are gone. An order that one
//! of them cannot follow is given to nobody: whoever gives it does so on a
//! copy of the delivery, and drops the copy on a refusal.
use super::{
    Agent, Traffic,
    walk::{Claims, PAST, Phase, Place, Ways, holds},
};
use crate::{Kind, motion::End, people::PersonId, regions::Doing};
use glam::{DVec2, DVec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupOrder {
    /// Off the job and to a place, where they hold. Each gets a spot by it.
    Go(Place),
    /// Off the job, and stay: where they stand, or where they were sent.
    Hold,
    /// Back to the work or the place they left.
    StandDown,
}

/// What makes someone one of a group.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Called {
    pub group: u16,
    /// Where someone was before the group's first order who has neither work
    /// nor a place of their own to go to after it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<End>,
    /// They were off the job before it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub was_off: bool,
}

crate::state::state!(Called { kept: group, left, was_off; });

/// Somebody who cannot follow an order, and why.
#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
pub struct Refused {
    pub resident: PersonId,
    pub why: String,
}

/// Between those who cannot follow an order and why.
pub(crate) const CANNOT: &str = " cannot: ";
pub(crate) const NEXT_REASON: &str = " · ";

/// What a refusal of the whole order says: everyone who cannot follow it, by
/// their reasons.
pub(crate) fn refusal(refused: &[Refused]) -> String {
    let mut reasons: Vec<&str> = Vec::new();
    for r in refused {
        if !reasons.contains(&r.why.as_str()) {
            reasons.push(&r.why);
        }
    }
    let line = |why: &&str| {
        let who = refused.iter().filter(|r| r.why == **why);
        let who: Vec<_> = who.map(|r| r.resident.to_string()).collect();
        who.join(", ") + CANNOT + why
    };
    reasons
        .iter()
        .map(line)
        .collect::<Vec<_>>()
        .join(NEXT_REASON)
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[schemars(extend("allOf" = [{"required":["result"], "properties":{"result":{"type":"string","const":"group"}}}]))]
pub struct Grouped {
    pub tick: u64,
    /// None once they have stood down.
    pub group: Option<u16>,
    /// Without a job here before the order, though they have one: standing
    /// down puts them back to it as well.
    pub were_off: Vec<PersonId>,
}

/// The way one of them would take.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct WayThere {
    pub resident: PersonId,
    /// From where they set out to where they stop, on the ground.
    #[schemars(with = "Vec<[f64; 3]>")]
    pub points: Vec<DVec3>,
}

/// What an order to several people does, before it is given.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct GroupOutlook {
    pub people: Vec<PersonId>,
    pub order: GroupOrder,
    /// Empty if the order is refused.
    pub ways: Vec<WayThere>,
    /// Whom standing down also puts back to work, see [`Grouped`].
    pub were_off: Vec<PersonId>,
    pub refused: Vec<Refused>,
}

/// What stands still because somebody left.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Waits {
    /// A process that needs them, what it makes and what is left of it.
    Process {
        site: String,
        good: String,
        left: u32,
    },
    /// Goods on order that nobody at work takes from there.
    Order {
        request: usize,
        good: String,
        from: String,
        to: String,
        units: u32,
    },
}

/// One of a group.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct Mustered {
    pub resident: PersonId,
    pub kind: Kind,
    pub doing: Doing,
    /// Whether they are where they hold.
    pub holds: bool,
    /// Whether they have no way there, be they out or still indoors.
    pub stopped: bool,
    /// Whether they lie there and follow no order any more.
    pub fallen: bool,
    /// The work they left: where, and what they make there unless they carry.
    pub site: Option<String>,
    pub makes: Option<String>,
    pub waits: Vec<Waits>,
}

#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct Group {
    pub group: u16,
    pub people: Vec<Mustered>,
    /// Who is no longer one of it since a delivery ended or began.
    pub parted: Vec<Parted>,
}

/// Somebody a delivery took out of their group as it ended, or as the next
/// one began: their seat was in it.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct Parted {
    pub group: u16,
    pub resident: PersonId,
    /// Where they are at work again, or would be.
    pub site: Option<String>,
    /// Whether another delivery began, or this one only ended.
    pub next: bool,
}

crate::state::state!(Parted { kept: group, resident, site, next; });

impl Traffic {
    /// Give several people one order, or say who cannot follow it. Then the
    /// delivery is not to be used any more: some of them follow it already.
    pub(crate) fn order_group(
        &mut self,
        people: &[PersonId],
        order: &GroupOrder,
        ways: &mut impl Ways,
    ) -> Result<Grouped, Vec<Refused>> {
        let mut refused = Vec::new();
        let (mut seats, mut idle) = (Vec::new(), Vec::new());
        for who in people.iter().collect::<BTreeSet<_>>() {
            let why = match self.seat(who) {
                Some(seat) if self.agents[seat].fallen.is_some() => "They have fallen",
                Some(seat) if self.agents[seat].moves.is_some() => {
                    "They finish a trip first, and then have other work"
                }
                Some(seat) if self.hands_full(seat).is_some() => {
                    "They bring a load where it belongs first"
                }
                Some(seat) if *order == GroupOrder::StandDown && !self.stands_down(seat) => {
                    idle.push(seat);
                    continue;
                }
                Some(seat) => {
                    seats.push(seat);
                    continue;
                }
                None => "They have no work in this delivery",
            };
            refused.push(Refused {
                resident: who.clone(),
                why: why.into(),
            });
        }
        if seats.is_empty() && refused.is_empty() {
            // It would change nothing for anybody.
            refused.extend(idle.into_iter().map(|seat| Refused {
                resident: self.agents[seat].person.clone().expect("found by it"),
                why: "They have no order to stand down from".into(),
            }));
        }
        let were_off = |t: &Self, seats: &[usize], was: &dyn Fn(&Agent) -> bool| {
            let off = seats.iter().map(|&seat| &t.agents[seat]);
            let builds = |a: &&Agent| (a.person.as_ref()).is_some_and(|p| t.builds_on(p).is_some());
            off.filter(|a| a.lane.is_some() && !builds(a) && was(a))
                .filter_map(|a| a.person.clone())
                .collect::<Vec<_>>()
        };
        let mut group = None;
        let off;
        if *order == GroupOrder::StandDown {
            off = were_off(self, &seats, &|a| {
                a.off && a.called.as_ref().is_none_or(|c| c.was_off)
            });
            self.each(&mut seats, &mut refused, ways, Self::stand_down);
        } else {
            off = were_off(self, &seats, &|a| a.off && a.called.is_none());
            group = Some(self.call(&seats));
            // From the back of each crew's file: with nobody coming up behind
            // them they turn where they are.
            seats.sort_by_key(|&seat| {
                let a = &self.agents[seat];
                (a.position.is_some(), a.elapsed, std::cmp::Reverse(seat))
            });
            self.each(&mut seats, &mut refused, ways, Self::leave_work);
            if let GroupOrder::Go(to) = order {
                self.nearest_first(&mut seats, to, ways);
                self.each(&mut seats, &mut refused, ways, |t, seat, ways| {
                    t.send(seat, to.clone(), ways).map(drop)
                });
            }
        }
        if !refused.is_empty() {
            return Err(refused);
        }
        // As an order to one of them does.
        for seat in seats {
            self.hold(seat);
        }
        Ok(Grouped {
            tick: self.tick,
            group,
            were_off: off,
        })
    }

    /// Whether an order to stand down changes anything for somebody.
    pub(crate) fn stands_down(&self, seat: usize) -> bool {
        let a = &self.agents[seat];
        let off = match self.building(seat) {
            Some((_, resting)) => resting,
            None if a.lane.is_some() => a.off,
            None => self.may_free(seat) == Ok(true),
        };
        a.fallen.is_none() && (a.called.is_some() || off)
    }

    /// One part of an order, for each of them in turn. Whoever is refused has
    /// no part in the rest.
    fn each<W: Ways>(
        &mut self,
        seats: &mut Vec<usize>,
        refused: &mut Vec<Refused>,
        ways: &mut W,
        mut run: impl FnMut(&mut Self, usize, &mut W) -> Result<(), String>,
    ) {
        seats.retain(|&seat| {
            ways.anew();
            let Err(why) = run(self, seat, ways) else {
                return true;
            };
            let resident = self.agents[seat].person.clone().expect("found by it");
            refused.push(Refused { resident, why });
            false
        });
    }

    /// These are a group from now on, and of no other: its number is the
    /// lowest that nobody else has.
    fn call(&mut self, seats: &[usize]) -> u16 {
        let others = (self.agents.iter().enumerate()).filter(|(seat, _)| !seats.contains(seat));
        let taken: BTreeSet<_> =
            (others.filter_map(|(_, a)| Some(a.called.as_ref()?.group))).collect();
        let group = (1..)
            .find(|n| !taken.contains(n))
            .expect("fewer groups than people");
        for &seat in seats {
            let goes = self.has_place(&self.agents[seat]);
            let a = &mut self.agents[seat];
            let called = a.called.take().map_or_else(
                || Called {
                    group,
                    left: (a.walk.as_ref())
                        .filter(|_| a.lane.is_none() && !goes)
                        .map(|w| w.last_goal().clone()),
                    was_off: a.off,
                },
                |old| Called { group, ..*old },
            );
            (a.called, a.free) = (Some(Box::new(called)), false);
        }
        group
    }

    /// They have an order of their own now.
    pub(crate) fn leave_group(&mut self, seat: usize) {
        self.agents[seat].called = None;
    }

    /// What they are to build, and whether they were taken off it.
    fn building(&self, seat: usize) -> Option<(usize, bool)> {
        let build = self.builds_on(self.agents[seat].person.as_ref()?)?;
        Some((build, self.builds()[build].resting))
    }

    fn leave_work(&mut self, seat: usize, ways: &mut impl Ways) -> Result<(), String> {
        if let Some((build, false)) = self.building(seat) {
            return self.rest(build, false, ways);
        }
        let a = &self.agents[seat];
        if a.off {
            // Nobody holds on the way home.
            let home = a.walk.as_ref().is_some_and(|w| w.to.is_none());
            if a.lane.is_none() && home && a.under_way() {
                self.stop_short(seat, ways);
            }
            return Ok(());
        }
        self.duty(seat, false, ways)?;
        // On their way back to work from an order before this one.
        self.stop_short(seat, ways);
        Ok(())
    }

    fn stand_down(&mut self, seat: usize, ways: &mut impl Ways) -> Result<(), String> {
        let called = self.agents[seat].called.take();
        if let Some((build, resting)) = self.building(seat) {
            return if resting {
                self.rest(build, true, ways)
            } else {
                Ok(())
            };
        }
        if self.agents[seat].lane.is_some() {
            // Whoever is at work is where the order wants them.
            return if self.agents[seat].off {
                self.duty(seat, true, ways).map(drop)
            } else {
                Ok(())
            };
        }
        let Some(called) = called else {
            if self.may_free(seat) == Ok(true) {
                self.set_free(seat, ways);
            }
            return Ok(());
        };
        let Some((left, at)) = called.left.and_then(|end| Some((end.clone(), end.spot()?))) else {
            self.set_free(seat, ways);
            return Ok(());
        };
        let (kind, to) = (self.agents[seat].kind, Place::Ground(at.to_array()));
        let others = self.claims(seat);
        let goal = if others.leave(at, 2. * PAST) && holds(kind, &left, ways) {
            left
        } else {
            ways.stop(kind, &to, &others)?
        };
        self.head_for(seat, Some(to), goal, ways)
    }

    /// Whoever is nearest to a place first: they get the nearest spot, and
    /// those who come later stop short of them or go round.
    fn nearest_first(&self, seats: &mut [usize], to: &Place, ways: &mut impl Ways) {
        let place = match to {
            Place::Ground(at) => Some(DVec2::from(*at)),
            // Without one everybody is refused for it in turn.
            Place::Site(_) => (seats.first())
                .and_then(|&seat| {
                    let kind = self.agents[seat].kind;
                    ways.stop(kind, to, &Claims::default()).ok()
                })
                .and_then(|end| end.spot()),
        };
        let Some(place) = place else { return };
        let far = |seat: usize| {
            let a = &self.agents[seat];
            let door = || match a.lane {
                Some(lane) => Some(self.lanes[lane].leg.forecast.points[0]),
                None => Some(a.walk.as_ref()?.way.leg.forecast.points[0]),
            };
            let at = a.at().or_else(door).unwrap_or(DVec3::INFINITY);
            at.xz().distance(place)
        };
        seats.sort_by(|&a, &b| far(a).total_cmp(&far(b)).then(a.cmp(&b)));
    }

    /// Every group, with who left which work for it and what waits for them.
    pub(crate) fn groups(&self) -> Vec<Group> {
        let numbers: BTreeSet<_> = (self.agents.iter())
            .filter_map(|a| Some(a.called.as_ref()?.group))
            .collect();
        let one = |group| {
            let of = |a: &Agent| a.called.as_ref().is_some_and(|c| c.group == group);
            let seats = (self.agents.iter().enumerate()).filter(|(_, a)| of(a));
            Group {
                group,
                people: seats.filter_map(|(seat, _)| self.mustered(seat)).collect(),
                parted: Vec::new(),
            }
        };
        numbers.into_iter().map(one).collect()
    }

    /// Whether somebody off the job is where they were ordered to be.
    pub(crate) fn holds_there(&self, seat: usize) -> bool {
        let a = &self.agents[seat];
        match &a.walk {
            Some(walk) => walk.phase == Phase::Stands && !walk.barred,
            None => a.position.is_none() && a.fallen.is_none(),
        }
    }

    /// Whether somebody has no way to where they were ordered, though they may
    /// not have set out: they go on once one opens.
    pub(crate) fn no_way_there(&self, seat: usize) -> bool {
        (self.agents[seat].walk.as_ref()).is_some_and(|walk| walk.barred)
    }

    pub(crate) fn mustered(&self, seat: usize) -> Option<Mustered> {
        let a = &self.agents[seat];
        let job = self.works_on(seat);
        let mut waits = Vec::new();
        if let Some(job) = job.filter(|job| self.waits_for(job).contains(&seat)) {
            waits.push(Waits::Process {
                site: job.process.site.clone(),
                good: job.process.output.good.clone(),
                left: job.process.batches - job.finished,
            });
        }
        for (request, demand, units, off) in self.unstaffed_orders() {
            if off.contains(&seat) {
                waits.push(Waits::Order {
                    request,
                    good: demand.good.clone(),
                    from: demand.from.clone(),
                    to: demand.to.clone(),
                    units,
                });
            }
        }
        Some(Mustered {
            resident: a.person.clone()?,
            kind: a.kind,
            doing: self.doing(seat).ok()?,
            holds: self.holds_there(seat),
            stopped: self.no_way_there(seat),
            fallen: a.fallen.is_some(),
            site: a.lane.map(|lane| self.lanes[lane].flow.from.clone()),
            makes: job.map(|job| job.process.output.good.clone()),
            waits,
        })
    }

    /// Whoever is of a group here, and whether they have a seat in a crew.
    pub(crate) fn called(&self) -> impl Iterator<Item = (&PersonId, u16, Option<&str>)> {
        (self.agents.iter()).filter_map(|a| {
            let site = a.lane.map(|lane| self.lanes[lane].flow.from.as_str());
            Some((a.person.as_ref()?, a.called.as_ref()?.group, site))
        })
    }
}
