//! Retire whole trips on turn, not metres on tick. Each live prefix remains
//! in Agent.elapsed until the entire crew turns, including early arrivals.
use super::{Lane, Leg, Traffic};
use crate::{
    fingerprint::{Canonical, Section, record},
    terrain::GROUND,
};
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::BTreeMap;

const MAX_ROUTES: usize = 4096;
const MAX_CUTS: usize = 65536;

#[derive(Debug, PartialEq, Serialize, JsonSchema)]
#[schemars(extend("allOf" = [{"required":["result"], "properties":{"result":{"type":"string","const":"surface_distance"}}}]))]
pub struct SurfaceDistance {
    pub tick: u64,
    /// [outbound, returning] for each lane in input order.
    #[schemars(length(min = 1, max = 256))]
    pub lanes_um: Vec<[u128; 2]>,
    #[schemars(length(max = 65536))]
    pub cells: Vec<CellDistance>,
    pub total_um: u128,
}

#[derive(Debug, PartialEq, Serialize, JsonSchema)]
pub struct CellDistance {
    pub level: String,
    /// Lower corner in world metres. Cells own [x,x+1) × [z,z+1).
    pub xz: [i32; 2],
    pub um: u128,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ledger {
    closed: Option<String>,
    lanes: Vec<Vec<Traversal>>,
    remaining_routes: usize,
    remaining_cuts: usize,
}

#[derive(Clone, Debug, PartialEq)]
struct Traversal {
    closed: Option<String>,
    to: String,
    returning: bool,
    avoid: Option<String>,
    cuts: Vec<Cut>,
    retired: u64,
}

#[derive(Clone, Debug, PartialEq)]
struct Cut {
    end: u64,
    level: String,
    xz: [i32; 2],
}

crate::state::state!(Ledger { kept: closed, lanes, remaining_routes, remaining_cuts; });
crate::state::state!(Traversal { kept: closed, to, returning, avoid, cuts, retired; });
crate::state::state!(Cut { kept: end, level, xz; });

// The remaining budgets follow from vector lengths. Retired detours may no
// longer have a live forecast; keep their directed, ordered cut tables.
impl Canonical for Ledger {
    fn feed(&self, out: &mut Section) {
        let Self {
            closed,
            lanes,
            remaining_routes: _,
            remaining_cuts: _,
        } = self;
        lanes.len().feed(out);
        for routes in lanes {
            routes.feed(out);
        }
        // Old trials have no policy keys and keep the original encoding.
        if lanes.iter().flatten().any(|r| r.closed.is_some()) {
            "closure_distance.v1".feed(out);
            closed.feed(out);
            for route in lanes.iter().flatten() {
                route.closed.feed(out);
            }
        }
    }
}
record!(Traversal: to, returning, avoid, cuts, retired; skip closed);
record!(Cut: end, level, xz);

fn um(metres: f64) -> u64 {
    (metres * 1_000_000.).round() as u64
}

impl Leg {
    pub(super) fn prefix_um(&self, elapsed: u64) -> u64 {
        um(self.forecast.goal(elapsed).min(self.forecast.distance))
    }

    fn cuts(&self, limit: usize) -> Result<Vec<Cut>, String> {
        let f = &self.forecast;
        let mut cuts: Vec<Cut> = Vec::new();
        let mut crossings = Vec::new();
        // Motion already splits facets, risers and grade rims. Within one
        // linear segment only integer X/Z planes can change the cell.
        for (i, pair) in f.points.windows(2).enumerate() {
            let start = self.offsets[i];
            if start >= f.distance {
                break;
            }
            let a = pair[0];
            let b = pair[1];
            let length = self.offsets[i + 1] - start;
            crossings.clear();
            for (p, q) in [(a.x, b.x), (a.z, b.z)] {
                for edge in (p.min(q).floor() as i32 + 1)..(p.max(q).ceil() as i32) {
                    crossings.push((f64::from(edge) - p) / (q - p));
                }
            }
            crossings.push(1.);
            crossings.sort_unstable_by(f64::total_cmp);
            let mut left = 0.;
            for &right in &crossings {
                let end = um((start + right * length).min(f.distance));
                let mid = a + (b - a) * ((left + right) * 0.5);
                left = right;
                if end == cuts.last().map_or(0, |c| c.end) {
                    continue;
                }
                let xz = [mid.x.floor() as i32, mid.z.floor() as i32];
                let level = f.level_at(i + 1, mid).unwrap_or(GROUND);
                if let Some(last) = cuts.last_mut()
                    && last.level == level
                    && last.xz == xz
                {
                    last.end = end;
                } else {
                    if cuts.len() == limit {
                        return Err(format!(
                            "distance tracking exceeds {MAX_CUTS} surface intervals"
                        ));
                    }
                    cuts.push(Cut {
                        end,
                        xz,
                        level: level.into(),
                    });
                }
            }
        }
        Ok(cuts)
    }
}

impl Traversal {
    fn matches(&self, lane: &Lane, closed: &Option<String>) -> bool {
        &self.closed == closed
            && self.to == lane.flow.to
            && self.returning == lane.returning
            && self.avoid.as_deref() == lane.detour.as_ref().map(|d| d.avoid.as_str())
    }

    // Consume sorted live tips once, rather than replaying the entire route
    // for every walker. Each interval receives differences of rounded ends.
    fn credit<'a>(
        &'a self,
        mut tips: &[(usize, u64)],
        cells: &mut BTreeMap<(&'a str, [i32; 2]), u128>,
    ) -> u128 {
        let mut start = 0;
        let mut total = 0;
        for cut in &self.cuts {
            if tips.is_empty() && self.retired == 0 {
                break;
            }
            let mut partial = 0;
            while let Some((&(_, tip), rest)) = tips.split_first()
                && tip <= cut.end
            {
                partial += u128::from(tip - start);
                tips = rest;
            }
            let full = self.retired + tips.len() as u64;
            let amount = partial + u128::from(full) * u128::from(cut.end - start);
            if amount != 0 {
                *cells.entry((&cut.level, cut.xz)).or_default() += amount;
            }
            total += amount;
            start = cut.end;
        }
        total
    }
}

impl Ledger {
    fn add(
        &mut self,
        id: usize,
        lane: &Lane,
        returning: bool,
        leg: &Leg,
        avoid: Option<&str>,
        walked: u64,
    ) -> Result<(), String> {
        let routes = &mut self.lanes[id];
        // Control compares positions, not level IDs. Keep the full cell key
        // here: even coincident cuts must not transfer credit between levels.
        let verify = |cuts: &[Cut]| -> Result<(), String> {
            let prefix = lane.leg.prefix_um(walked);
            if prefix == 0 {
                return Ok(());
            }
            let old = routes
                .iter()
                .find(|r| r.matches(lane, &self.closed))
                .unwrap();
            for (a, b) in old.cuts.iter().zip(cuts) {
                if a.end.min(prefix) != b.end.min(prefix) || a.xz != b.xz || a.level != b.level {
                    break;
                }
                if a.end >= prefix {
                    return Ok(());
                }
            }
            Err("detour changes an already travelled surface".into())
        };
        if let Some(route) = routes.iter().find(|r| {
            r.closed == self.closed
                && r.to == lane.flow.to
                && r.returning == returning
                && r.avoid.as_deref() == avoid
        }) {
            return verify(&route.cuts);
        }
        if self.remaining_routes == 0 {
            return Err(format!(
                "distance tracking exceeds {MAX_ROUTES} directed routes"
            ));
        }
        let cuts = leg.cuts(self.remaining_cuts)?;
        verify(&cuts)?;
        self.remaining_routes -= 1;
        self.remaining_cuts -= cuts.len();
        routes.push(Traversal {
            closed: self.closed.clone(),
            to: lane.flow.to.clone(),
            returning,
            avoid: avoid.map(str::to_owned),
            cuts,
            retired: 0,
        });
        Ok(())
    }

    pub(super) fn divert(
        &mut self,
        id: usize,
        lane: &Lane,
        leg: &Leg,
        road: &str,
        walked: u64,
    ) -> Result<(), String> {
        self.add(id, lane, lane.returning, leg, Some(road), walked)
    }

    pub(super) fn current(&self, id: usize, lane: &Lane) -> usize {
        self.lanes[id]
            .iter()
            .position(|r| r.matches(lane, &self.closed))
            .expect("registered directed route")
    }

    pub(super) fn retire(&mut self, id: usize, lane: &Lane) {
        let current = self.current(id, lane);
        let mut count = lane.arrived;
        for tail in &lane.tails {
            self.lanes[id][tail.traversal.expect("tracked cohort")].retired +=
                u64::from(tail.count);
            count -= tail.count;
        }
        // Even across reorders: at most 256 requests of u32::MAX units.
        self.lanes[id][current].retired += u64::from(count);
    }

    pub(super) fn retired_um(&self, id: usize) -> u128 {
        self.lanes[id]
            .iter()
            .map(|r| u128::from(r.retired) * u128::from(r.cuts.last().map_or(0, |c| c.end)))
            .sum()
    }
}

impl Traffic {
    pub(crate) fn track_distance(&mut self, closed: Option<&str>) -> Result<(), String> {
        if self.tick != 0
            || self.distance.is_some()
            || self.lanes.iter().any(|l| l.detour.is_some())
        {
            return Err(
                "track_distance requires tick zero, before any diversion or tracking".into(),
            );
        }
        self.distance = Some(Ledger {
            closed: None,
            lanes: vec![Vec::new(); self.lanes.len()],
            remaining_routes: MAX_ROUTES,
            remaining_cuts: MAX_CUTS,
        });
        if let Err(e) = self.register_routes(closed) {
            self.distance = None;
            return Err(e);
        }
        Ok(())
    }

    pub(super) fn register_routes(&mut self, closed: Option<&str>) -> Result<(), String> {
        let ledger = self.distance.as_mut().expect("tracking");
        ledger.closed = closed.map(str::to_owned);
        for (id, lane) in self.lanes.iter().enumerate() {
            let mut register = |route: &Lane| -> Result<(), String> {
                let base = route.detour.as_ref().map_or(&route.leg, |d| &d.original);
                ledger.add(id, route, route.returning, base, None, 0)?;
                if let Some(reverse) = &route.reverse {
                    ledger.add(id, route, !route.returning, reverse, None, 0)?;
                }
                Ok(())
            };
            if let Some(board) = &self.supply {
                for route in board.routes(id) {
                    register(route)?;
                }
            } else {
                register(lane)?;
            }
            if let Some(detour) = &lane.detour {
                ledger.add(id, lane, lane.returning, &lane.leg, Some(&detour.avoid), 0)?;
            }
        }
        Ok(())
    }

    pub(crate) fn surface_distance(&self) -> Result<SurfaceDistance, String> {
        let ledger = self
            .distance
            .as_ref()
            .ok_or("use track_distance at tick zero first")?;
        let mut cells = BTreeMap::new();
        let mut lanes_um = vec![[0; 2]; self.lanes.len()];
        let mut agents = self.agents.as_slice();
        let mut tips = Vec::new();
        for (id, lane) in self.lanes.iter().enumerate() {
            let group = agents.split_off(..usize::from(lane.flow.count)).unwrap();
            tips.clear();
            let current = ledger.current(id, lane);
            tips.extend(group.iter().map(|a| {
                let index = a.tail.map_or(current, |i| {
                    lane.tails[i].traversal.expect("tracked cohort")
                });
                (index, lane.prefix_um(a))
            }));
            tips.sort_unstable();
            let routes = &ledger.lanes[id];
            let mut pending = &tips[..];
            for (index, route) in routes.iter().enumerate() {
                let n = pending.partition_point(|(route, _)| *route == index);
                let live = pending.split_off(..n).unwrap();
                lanes_um[id][usize::from(route.returning)] += route.credit(live, &mut cells);
            }
        }
        Ok(SurfaceDistance {
            tick: self.tick,
            total_um: lanes_um.iter().flatten().sum(),
            lanes_um,
            cells: cells
                .into_iter()
                .map(|((level, xz), um)| CellDistance {
                    level: level.into(),
                    xz,
                    um,
                })
                .collect(),
        })
    }
}

#[test]
fn refused_migration_preserves_even_private_dispatch_and_distance_state() {
    use crate::{Reply, Session, Trial};
    // Force each ledger limit independently without simulating thousands of
    // routes. Move one *stored* cell for the third case to challenge the
    // surface identity check even though the geometry matches.
    for (case, expected) in [
        (0, "distance tracking exceeds 4096 directed routes"),
        (1, "distance tracking exceeds 65536 surface intervals"),
        (2, "road closure changes an already travelled surface"),
    ] {
        let mut s = Session::default();
        for line in include_str!("../../scenes/diversion.jsonl")
            .lines()
            .take(1)
            .chain(
                include_str!("../../tests/traces/live-closure.jsonl")
                    .lines()
                    .take(4),
            )
        {
            s.execute(serde_json::from_str(line).unwrap()).unwrap();
        }
        let Some(Trial::Traffic(live)) = &mut s.trial else {
            unreachable!()
        };
        let ledger = live.distance.as_mut().unwrap();
        match case {
            0 => ledger.remaining_routes = 0,
            1 => ledger.remaining_cuts = 0,
            _ => ledger.lanes[0][0].cuts[0].xz[0] += 1,
        }
        let old = live.clone();
        let fingerprint = old.fingerprint(&s.world);
        let command =
            serde_json::from_str(r#"{"op":"road_closure","id":"bridge","action":"close"}"#)
                .unwrap();
        let Reply::RoadClosure(reply) = s.execute(command).unwrap() else {
            unreachable!()
        };
        assert!(!reply.closed && reply.rerouted.is_empty() && reply.past_fork.is_empty());
        assert_eq!(reply.stranded.len(), 1);
        assert_eq!(reply.stranded[0].error.clone().in_full(), expected);
        assert!(s.closed_road.is_none());
        let live = s.traffic().unwrap();
        live.assert_same_state(&old);
        assert_eq!(live.fingerprint(&s.world).combined, fingerprint.combined);
    }
}

#[test]
fn lane_distance_refuses_overflow_within_one_live_lane() {
    let mut s = crate::Session::default();
    for line in include_str!("../../scenes/diversion.jsonl").lines().take(2) {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    // Synthesize the live prefixes instead of simulating 36 billion ticks.
    // At 2 m/s, 16,384 × 1.2e15 µm exceeds u64; half that fits.
    let mut t = s.traffic().unwrap().clone();
    std::sync::Arc::make_mut(&mut t.lanes[0].leg)
        .forecast
        .distance = 1_200_000_000.;
    t.agents[0].elapsed = 36_000_000_000;
    t.agents = vec![t.agents[0].clone(); 16_384];
    assert_eq!(
        t.lane_distance().unwrap_err(),
        "lane_distance exceeds u64; read surface_distance instead"
    );
    t.agents.truncate(8192);
    assert_eq!(
        t.lane_distance().unwrap().total_um,
        9_830_400_000_000_000_000
    );
}

#[test]
fn blocked_walker_keeps_the_contact_tick_while_the_queue_moves() {
    use crate::{Command, Session, traffic::State};
    let mut plan: crate::Plan =
        serde_json::from_str(include_str!("../../scenes/highroad.json")).unwrap();
    plan.sites.get_mut("mill").unwrap().door_angle = Some(0.);
    let mut s = Session::default();
    s.execute(Command::Map { plan }).unwrap();
    s.execute(
        serde_json::from_str(
            r#"{"op":"traffic","flows":[{"from":"bakery","to":"mill","count":2,"interval_ticks":60}]}"#,
        )
        .unwrap(),
    )
    .unwrap();

    // The 87 m switchback stops 0.5 + 0.155 + 0.3 m short at the
    // closed door. At 2 m/s, ceil(86.045 × 30) = 2582 ticks.
    // A follower two metres behind keeps the trial live after contact.
    for (ticks, now, following) in [(2582, 2582, 2522), (30, 2612, 2552)] {
        s.execute(Command::Step { ticks }).unwrap();
        let t = s.traffic().unwrap();
        assert_eq!(t.tick, now);
        assert_eq!(t.agents[0].state, State::Blocked);
        assert_eq!(t.agents[0].elapsed, 2582);
        assert_eq!(t.agents[1].state, State::Walking);
        assert_eq!(t.agents[1].elapsed, following);
    }
}

#[test]
fn diversion_cannot_reassign_a_walked_prefix() {
    let mut s = crate::Session::default();
    for line in include_str!("../../scenes/diversion.jsonl").lines().take(2) {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    s.execute(crate::Command::TrackDistance {}).unwrap();
    let t = s.traffic().unwrap();
    let lane = &t.lanes[0];
    let mut ledger = t.distance.clone().unwrap();
    ledger.lanes[0][0].retired = 7; // also catch clearing old credit on failure
    let before = ledger.clone();
    let mut map = s.world.snapshot();
    map.avoid_road = Some("bridge");
    let detour = Leg::between(&map, "bakery", "mill", lane.leg.forecast.size.x).unwrap();
    // Both prefixes fit the controller's 1e-8 m tolerance, but shifting
    // the z=0 approach north of the integer boundary changes its row.
    let mut shifted = (*detour).clone();
    for p in &mut shifted.forecast.points {
        p.z -= 1e-9;
    }
    assert_eq!(
        ledger.divert(0, lane, &shifted, "bridge", 160).unwrap_err(),
        "detour changes an already travelled surface"
    );
    assert_eq!(ledger, before);
    ledger.divert(0, lane, &detour, "bridge", 160).unwrap();
    assert_eq!(ledger.lanes[0].len(), 2);

    // No authored detour differs only in level. Change just the cached
    // owner to exercise this check independently of endpoints and XZ.
    ledger.lanes[0][1].cuts[0].level = "deck".into();
    let before_level_refusal = ledger.clone();
    assert_eq!(
        ledger.divert(0, lane, &detour, "bridge", 160).unwrap_err(),
        "detour changes an already travelled surface"
    );
    assert_eq!(ledger, before_level_refusal);
    // One ordinary route plus one detour; seven retired trips from
    // x=-11.5 to x=11.5 still belong to the original 23 m crossing.
    assert_eq!(ledger.remaining_routes, 4094);
    assert_eq!(ledger.retired_um(0), 161_000_000);

    // A detour registered before departure is legal even with a
    // different first cell. Reusing its stored cuts later is not.
    let mut cached = before;
    cached.divert(0, lane, &shifted, "bridge", 0).unwrap();
    let before = cached.clone();
    assert_eq!(
        cached.divert(0, lane, &shifted, "bridge", 160).unwrap_err(),
        "detour changes an already travelled surface"
    );
    assert_eq!(cached, before);
}

#[test]
fn reassignment_retires_partial_crews_without_allocating_and_hashes_counts() {
    use super::{TrafficStatus, allocations::ALLOCATIONS};
    use crate::{Command, Session};
    let mut s = Session::default();
    for line in include_str!("../../scenes/supply.jsonl").lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    s.execute(Command::TrackDistance {}).unwrap();
    let mut t = s.traffic().unwrap().clone();
    assert_eq!(t.census().worker_limit, 1);
    ALLOCATIONS.set(0);
    t.advance(12000).unwrap();
    assert_eq!(ALLOCATIONS.get(), 0);
    assert_eq!(t.status, TrafficStatus::Shortage);
    let before = t.fingerprint(&s.world);
    let routes = &mut t.distance.as_mut().unwrap().lanes[0];
    assert_eq!(routes.len(), 4);
    for r in routes.iter() {
        assert_eq!(r.retired, if r.to == "store" { 1 } else { 5 });
    }
    routes[0].retired -= 1;
    assert_ne!(
        before.sections["lanes"],
        t.fingerprint(&s.world).sections["lanes"]
    );
}
