//! A hold is an order to one convoy, not a pause of the clock. Diversion
//! is explicit: keep the current leg's start, end and already walked prefix.
use super::{Leg, MotionStatus, State, Traffic, World};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    Hold,
    Release,
    /// Exclude one authored road on this leg, without editing the world.
    Avoid(String),
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Serialize)]
pub(super) struct Detour {
    pub avoid: String,
    #[serde(skip)]
    pub original: std::sync::Arc<Leg>,
}

crate::state::state!(Detour { kept: avoid, original; });

#[cfg(feature = "viewer")]
pub(crate) struct Convoy<'a> {
    pub request: Option<usize>,
    pub yield_to: Option<usize>,
    pub returning: bool,
    pub held: bool,
    pub arrived: bool,
    pub current: &'a crate::Motion,
    pub detour: Option<(&'a str, &'a crate::Motion)>,
}

impl Traffic {
    #[cfg(feature = "viewer")]
    pub(crate) fn flows(&self) -> impl ExactSizeIterator<Item = &super::Flow> {
        self.lanes.iter().map(|l| &l.flow)
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn convoy(&self, index: usize) -> Option<Convoy<'_>> {
        let lane = self.lanes.get(index)?;
        Some(Convoy {
            request: lane.delivery.as_ref().map(|d| d.request),
            yield_to: lane.yield_to,
            returning: lane.returning,
            held: lane.held,
            arrived: lane.arrived == lane.active,
            current: &lane.leg.forecast,
            detour: lane
                .detour
                .as_ref()
                .map(|d| (d.avoid.as_str(), &d.original.forecast)),
        })
    }

    pub(crate) fn control(
        &mut self,
        resident: Option<(&World, Option<&str>)>,
        index: usize,
        action: Control,
    ) -> Result<(), String> {
        if self.status != super::TrafficStatus::Running {
            return Err("convoy orders require a running traffic trial".into());
        }
        let Some(lane) = self.lanes.get(index) else {
            return Err(format!("unknown lane {index}"));
        };
        if lane.arrived == lane.active {
            return Err("convoy already at destination".into());
        }
        let begin: usize = self.lanes[..index]
            .iter()
            .map(|l| usize::from(l.flow.count))
            .sum();
        let people = &mut self.agents[begin..begin + usize::from(lane.flow.count)];
        match action {
            Control::Hold => {
                if people.iter().any(|a| a.state == State::Blocked) {
                    return Err("convoy already physically blocked".into());
                }
                self.lanes[index].held = true;
                for a in people {
                    if a.state == State::Walking {
                        a.state = State::Waiting;
                    }
                }
            }
            Control::Release => {
                if !lane.held {
                    return Err("convoy is not held".into());
                }
                self.lanes[index].held = false;
            }
            Control::Avoid(road) => {
                let (world, closed_road) =
                    resident.ok_or("avoid not supported on a streamed session yet")?;
                if !lane.held {
                    return Err("hold the convoy before diverting it".into());
                }
                if lane.detour.is_some() {
                    return Err("this leg already has a diversion".into());
                }
                if !lane.tails.is_empty() {
                    return Err("cannot divert a split leg".into());
                }
                if lane.arrived != 0 {
                    return Err("some carriers have already arrived".into());
                }
                if !world.roads.contains_key(&road) {
                    return Err(format!("unknown authored road {road}"));
                }

                // Solve on the unchanged network, not a fresh layout with
                // new footpaths or freshly generated roads in the gap.
                let mut map = world.snapshot_with(closed_road);
                map.avoid_road = Some(&road);
                let current = &lane.leg.forecast;
                let [from, to] = current.between.as_ref().expect("building route");
                let next = Leg::between(&map, from, to, current.size.x)?;
                if let MotionStatus::Blocked { hit } = &next.forecast.status {
                    return Err(format!("detour blocked by {} / {:?}", hit.site, hit.part));
                }
                if lane.leg.same_path(&next) {
                    return Err(format!("avoiding {road} does not change this route"));
                }
                let walked = people.iter().map(|a| a.elapsed).max().unwrap();
                if next.forecast.tick <= walked
                    || !lane.leg.shares_prefix(&next, current.goal(walked))
                {
                    return Err("convoy has already passed the fork".into());
                }
                let reserve = self.supply.as_ref().is_some_and(|s| s.right_of_way);
                if reserve {
                    super::priority::check_detour(&self.lanes, index, &next)?;
                }
                if let Some(ledger) = &mut self.distance {
                    ledger.divert(index, lane, &next, &road, walked)?;
                }
                // No mutations until all checks pass. Preserve even the
                // exact stored positions. Collinear cuts may have changed.
                for person in people {
                    if person.position.is_some() {
                        person.next = next.sample(person.elapsed).1;
                    }
                }
                let lane = &mut self.lanes[index];
                let original = std::mem::replace(&mut lane.leg, next);
                lane.detour = Some(Box::new(Detour {
                    avoid: road,
                    original,
                }));
                // A new route can now conflict with a formerly disjoint
                // street. Keep its original bounds for later trips too.
                self.districts.partition(&self.lanes);
                if reserve {
                    super::priority::admit(&mut self.lanes, &self.agents, None);
                }
            }
        }
        Ok(())
    }
}

impl Leg {
    fn same_path(&self, other: &Self) -> bool {
        (self.forecast.distance - other.forecast.distance).abs() <= 1e-8
            && self.shares_prefix(other, self.forecast.distance.min(other.forecast.distance))
    }

    fn shares_prefix(&self, other: &Self, distance: f64) -> bool {
        // Piecewise linear in arc length: equality at all breakpoints of
        // both legs and the tip proves equality between them as well.
        self.offsets
            .iter()
            .chain(&other.offsets)
            .copied()
            .filter(|&d| d < distance)
            .chain([distance])
            .all(|d| self.point(d).0.distance(other.point(d).0) <= 1e-8)
    }
}
