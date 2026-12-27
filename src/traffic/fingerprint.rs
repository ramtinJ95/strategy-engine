//! Sections are computed only on request, never during advancement.
use super::{
    Agent, Amount, Assignment, Cargo, Demand, Flow, Lane, Leg, Manifest, Order, Phase, Process,
    State, Stock, Traffic, TrafficStatus, Work,
    control::Detour,
    recall::{Phase as Leaving, Recall},
    strike::{Strike, Strikes},
    walk::Walk,
};
use crate::{
    Fingerprint, World,
    fingerprint::{Canonical, Section, record, tags},
    motion::End,
};

tags!(State { Idle = 0, Queued = 1, Walking = 2, Waiting = 3, Blocked = 4, Arrived = 5 });
tags!(TrafficStatus { Running = 0, Complete = 1, Shortage = 2, Stalled = 3 });
tags!(Cargo { Crate = 0 });
tags!(Phase { Preparing = 0, Ready = 1, Travelling = 2, Working = 3, AwaitingReturn = 4,
    Returning = 5, Finished = 6 });

record!(Order: job, prepare_ticks, unit_ticks, units);
record!(Flow: from, to, count, interval_ticks, trips, cargo, orders);
record!(Assignment: order, phase, units_done, ticks_left);
record!(Work: assigned, preparing, working, finished, units_done);
record!(Stock: site, good, units);
record!(Demand: from, to, good, units);
record!(Amount: good, units);
record!(Process: site, inputs, output, batches, ticks; skip workers);
record!(Manifest: at_source, carried, delivered);
record!(Detour: avoid, original);
// level_names is scratch capacity; Agent.level holds the current name.
record!(Lane: flow, leg, reverse, active, delivery, yield_to, held, detour, manifest, trip,
    returning, started_at, arrived, ready_at; skip level_names, tails, yield_walker, barred, hires);
record!(super::migration::Tail: leg, remaining, count, distance_um, traversal; skip barred);

impl Canonical for &super::group::Called {
    fn feed(&self, out: &mut Section) {
        let super::group::Called {
            group,
            left,
            was_off,
        } = self;
        group.feed(out);
        left.feed(out);
        was_off.feed(out);
    }
}

impl Canonical for End {
    fn feed(&self, out: &mut Section) {
        match self {
            Self::Door(id) => {
                0u8.feed(out);
                id.feed(out);
            }
            Self::Beside { road, side } => {
                1u8.feed(out);
                road.feed(out);
                side.feed(out);
            }
            Self::Here(at) => {
                2u8.feed(out);
                at.feed(out);
            }
            Self::At(at) => {
                3u8.feed(out);
                at.feed(out);
            }
        }
    }
}

// The way follows from the ends, the land and what is walked of it; the leg
// itself tells of an older layout.
impl Canonical for &Walk {
    fn feed(&self, out: &mut Section) {
        let Walk {
            phase,
            to: _,
            position,
            from,
            goal,
            way,
            elapsed,
            next,
            until,
            aside,
            waits_for,
            asked,
            then,
            stuck,
            former,
            barred: _, // After everyone's walks, once anyone is.
        } = self;
        (*phase as u8).feed(out);
        position.feed(out);
        for end in [
            Some(from),
            Some(goal),
            then.as_ref().map(|_| self.last_goal()),
        ] {
            end.is_some().feed(out);
            if let Some(end) = end {
                end.feed(out);
            }
        }
        way.leg.feed(out);
        elapsed.feed(out);
        next.feed(out);
        until.feed(out);
        for part in aside.iter() {
            part.side.feed(out);
            part.stepped.feed(out);
            part.back.feed(out);
        }
        waits_for.feed(out);
        asked.feed(out);
        stuck.feed(out);
        for old in former.iter() {
            old.at.feed(out);
        }
    }
}

impl Canonical for Strikes {
    fn feed(&self, out: &mut Section) {
        self.sought.feed(out);
    }
}

impl Canonical for &Strike {
    fn feed(&self, out: &mut Section) {
        let Strike {
            target,
            prey,
            hit,
            look,
            lost,
            waits: _, // Words for `lost` and `look`.
            post,
            then,
        } = self;
        target.feed(out);
        // Only of those who strike at sight.
        prey.who.iter().for_each(|who| who.feed(out));
        prey.last.into_iter().flatten().for_each(|n| n.feed(out));
        prey.chase
            .then_some(true)
            .iter()
            .for_each(|on| on.feed(out));
        hit.map(|h| h.at).feed(out);
        look.feed(out);
        lost.feed(out);
        // Only of those who keep a post.
        if let Some(post) = post {
            "post".feed(out);
            match post {
                super::walk::Place::Site(id) => (0u8.feed(out), id.feed(out)),
                super::walk::Place::Ground(at) => (1u8.feed(out), at.feed(out)),
            };
        }
        // Only of those sent at a part who struck at something before.
        if let Some(then) = then {
            "then".feed(out);
            then.feed(out);
        }
    }
}

impl Canonical for &Recall {
    fn feed(&self, out: &mut Section) {
        let Recall {
            phase,
            order,
            from,
            trailed: _, // Looked up again before every tick.
        } = self;
        match phase {
            Leaving::On { turn, side } => {
                0u8.feed(out);
                turn.feed(out);
                side.feed(out);
            }
            Leaving::Aside { side, stepped } => {
                1u8.feed(out);
                side.feed(out);
                stepped.feed(out);
            }
            Leaving::Home => 2u8.feed(out),
            Leaving::Back => 3u8.feed(out),
        }
        order.feed(out);
        from.feed(out);
    }
}

impl Canonical for Leg {
    fn feed(&self, out: &mut Section) {
        let Self {
            forecast,
            bounds: (lo, hi),
            corridor: _, // District broad phase derived from forecast and bounds.
            offsets,
            trails: _, // Towed paths derived from the forecast and the vehicle kit.
            course: _, // Turns on the map, derived from the forecast.
            cause: _,  // Told to the player, and moves nobody.
        } = self;
        forecast.feed(out);
        lo.feed(out);
        hi.feed(out);
        offsets.feed(out);
    }
}

impl Traffic {
    pub(crate) fn fingerprint(&self, world: &World) -> Fingerprint {
        self.fingerprint_using(world, &super::Dispatcher::Native, None)
    }

    /// The combined digest keeps v2 section order: dispatch.v1 extends the
    /// supply initializer, before lanes with its optional road_closure.v1.
    pub(crate) fn fingerprint_using(
        &self,
        world: &World,
        rule: &super::Dispatcher,
        closed_road: Option<&str>,
    ) -> Fingerprint {
        self.fingerprint_sections(Section::plan(world).finish(), rule, closed_road)
    }

    pub(crate) fn fingerprint_with_plan(&self, plan: String) -> Fingerprint {
        self.fingerprint_sections(plan, &super::Dispatcher::Native, None)
    }

    fn fingerprint_sections(
        &self,
        plan: String,
        rule: &super::Dispatcher,
        closed_road: Option<&str>,
    ) -> Fingerprint {
        let Self {
            tick,
            status,
            arrived,
            agents,
            lanes,
            supply,
            custody,
            distance,
            work,
            districts: _,
            pool: _,
            workers_last_tick: _,
            task_workers_last_tick: _,
            strikes,
            handed,
            gathers,
            seats: _,
        } = self;

        let mut clock = Section::new("clock");
        tick.feed(&mut clock);
        status.feed(&mut clock);
        arrived.feed(&mut clock);

        let mut residents = Section::new("residents");
        let mut jobs = Section::new("work");
        work.feed(&mut jobs);
        agents.len().feed(&mut residents);
        agents.len().feed(&mut jobs);
        for Agent {
            lane,
            release,
            state,
            position,
            level,
            wait_ticks,
            arrived_at,
            task,
            elapsed,
            next,
            tail: _,
            off: _,
            recall: _,
            walk: _,
            called: _,
            person: _,
            kind: _,
            strike: _,
            ready: _,
            fallen: _,
            moves: _,
            home: _,
            free: _,
        } in agents
        {
            // Whoever has none is out alone: `loose.v1` tells.
            lane.unwrap_or(lanes.len()).feed(&mut residents);
            release.feed(&mut residents);
            state.feed(&mut residents);
            position.feed(&mut residents);
            level.feed(&mut residents);
            wait_ticks.feed(&mut residents);
            arrived_at.feed(&mut residents);
            elapsed.feed(&mut residents);
            next.feed(&mut residents);
            task.feed(&mut jobs);
        }

        // Optional, like the suffixes below: nobody was ever taken off.
        if agents.iter().any(|a| a.off || a.recall.is_some()) {
            "duty.v1".feed(&mut residents);
            for agent in agents {
                agent.off.feed(&mut residents);
                agent.recall.as_deref().feed(&mut residents);
            }
        }

        // Nobody walks alone.
        if agents.iter().any(|a| a.walk.is_some()) {
            "walk.v1".feed(&mut residents);
            for agent in agents {
                agent.walk.as_deref().feed(&mut residents);
            }
            for lane in lanes {
                lane.yield_walker.feed(&mut residents);
            }
        }
        // Optional, so a walk from before open ground keeps its bytes.
        let barred = |a: &super::Agent| a.walk.as_ref().is_some_and(|w| w.barred);
        if agents.iter().any(barred) {
            "barred.v1".feed(&mut residents);
            for agent in agents {
                barred(agent).feed(&mut residents);
            }
        }

        // Optional: every crew has a way.
        let routes = supply.iter().flat_map(|b| &b.requests).map(|r| &r.route);
        let shut = (lanes.iter().chain(routes))
            .flat_map(|l| std::iter::once(l.barred).chain(l.tails.iter().map(|t| t.barred)));
        if shut.clone().any(|barred| barred) {
            "shut.v1".feed(&mut residents);
            shut.for_each(|barred| barred.feed(&mut residents));
        }

        // Optional: no crew looks for people.
        if lanes.iter().any(|l| l.hires.is_some()) {
            "hires.v1".feed(&mut residents);
            lanes.iter().for_each(|l| l.hires.feed(&mut residents));
        }

        // Optional: everyone is on a crew and of the first kind.
        if (agents.iter()).any(|a| a.lane.is_none() || a.kind != Default::default()) {
            "loose.v1".feed(&mut residents);
            for agent in agents {
                agent.lane.is_none().feed(&mut residents);
                agent.kind.feed(&mut residents);
            }
        }

        // Optional: nobody strikes here, and nobody has fallen.
        let struck = |a: &Agent| a.strike.is_some() || a.fallen.is_some() || a.ready > *tick;
        if agents.iter().any(struck) {
            "harm.v1".feed(&mut residents);
            strikes.feed(&mut residents);
            for agent in agents {
                agent.strike.as_deref().feed(&mut residents);
                agent.ready.feed(&mut residents);
                agent.fallen.as_deref().map(|f| f.at).feed(&mut residents);
            }
        }
        // Optional: nobody was ever ordered with others.
        if agents.iter().any(|a| a.called.is_some()) {
            "group.v1".feed(&mut residents);
            for agent in agents {
                agent.called.as_deref().feed(&mut residents);
            }
        }
        // Optional: nobody here lives anywhere.
        if gathers.is_some() || agents.iter().any(|a| a.free || a.home.is_some()) {
            "place.v1".feed(&mut residents);
            gathers.feed(&mut residents);
            for agent in agents {
                agent.home.feed(&mut residents);
                agent.free.feed(&mut residents);
            }
        }
        // Optional: nobody ever changed jobs.
        if !handed.kept.is_empty() || agents.iter().any(|a| a.moves.is_some()) {
            "job.v1".feed(&mut residents);
            for agent in agents {
                agent.moves.feed(&mut residents);
            }
            handed.dropped.feed(&mut residents);
            for old in &handed.kept {
                old.tick.feed(&mut residents);
                old.seat.feed(&mut residents);
                old.who.feed(&mut residents);
            }
        }

        let mut admission = Section::new("lanes");
        lanes.feed(&mut admission);
        // Optional, versioned suffix: untracked trials keep v2 byte for byte.
        // Retired traversals cannot be derived after a turn or reassignment.
        if let Some(ledger) = distance {
            "surface_distance.v1".feed(&mut admission);
            ledger.feed(&mut admission);
        }
        if let Some(id) = closed_road {
            "road_closure.v1".feed(&mut admission);
            id.feed(&mut admission);
        }
        // A reopened road can still have carriers finishing an older leg.
        if lanes.iter().any(|lane| !lane.tails.is_empty()) {
            "walked_prefix.v1".feed(&mut admission);
            for lane in lanes {
                lane.tails.feed(&mut admission);
            }
            for agent in agents {
                agent.tail.feed(&mut admission);
            }
        }
        let mut initializer = Section::new("initializer");
        let mut stock = Section::new("supply");
        let mut production = Section::new("production");
        supply.is_some().feed(&mut initializer);
        supply.is_some().feed(&mut stock);
        supply.is_some().feed(&mut production);
        lanes.len().feed(&mut initializer);
        for lane in lanes {
            if supply.is_some() {
                // Crews can change destination, never home or roster size.
                let Flow {
                    from,
                    count,
                    to: _,
                    interval_ticks: _,
                    trips: _,
                    cargo: _,
                    orders: _,
                } = &lane.flow;
                from.feed(&mut initializer);
                count.feed(&mut initializer);
            } else {
                lane.flow.feed(&mut initializer);
            }
        }
        if let Some(board) = supply {
            board.fingerprint(&mut initializer, &mut stock, &mut production);
            if let Some(source) = rule.source() {
                "rules".feed(&mut initializer);
                source.feed(&mut initializer);
            }
        }

        let mut deliveries = Section::new("custody");
        custody.feed(&mut deliveries);
        for loss in self.losses() {
            "lost.v2".feed(&mut deliveries);
            loss.tick.feed(&mut deliveries);
            loss.ticket.feed(&mut deliveries);
            loss.good.feed(&mut deliveries);
            loss.by.feed(&mut deliveries);
            let bound = loss.bound.as_ref();
            (bound.map(|b| [b.from.clone(), b.to.clone()])).feed(&mut deliveries);
            loss.at.feed(&mut deliveries);
            loss.now.feed(&mut deliveries);
            if loss.look != 0 {
                loss.look.feed(&mut deliveries);
            }
            if loss.frees {
                "frees".feed(&mut deliveries);
            }
        }
        // Only where the walkers are somebody.
        let staffed = agents.iter().any(|a| a.person.is_some());
        let people = staffed.then(|| {
            let mut people = Section::new("people");
            for agent in agents {
                agent.person.feed(&mut people);
            }
            people
        });
        let sections = [
            initializer,
            clock,
            residents,
            admission,
            stock,
            production,
            jobs,
            deliveries,
        ];
        Fingerprint::new(*tick, plan, sections.into_iter().chain(people))
    }
}
