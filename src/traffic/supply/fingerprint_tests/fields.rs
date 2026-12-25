use super::{session, step};
use crate::{
    Session,
    fingerprint::tests::{Case, Probe, fields},
    traffic::{
        Agent, Assignment, Cargo, Flow, Lane, Leg, Manifest, Order, Phase, State, Traffic,
        TrafficStatus, Work, control::Detour, supply::*,
    },
};
use std::sync::Arc;

// One clone per row. Change locally plausible values without repairing dependent
// counters or advancing the clone: the walk must read the stored state, not infer it.
// Some immutable inputs also belong to a live section; require exactly both.
#[test]
fn fingerprint_tracks_each_delivery_field() {
    let mut s = session(include_str!("../../../../scenes/production.jsonl"));
    s.execute(crate::Command::TrackDistance {}).unwrap();
    step(&mut s, 360);
    let p = Probe::new(&s);

    p.check(
        |t| t,
        fields!(Traffic(v) {
            tick ["clock"] => *v += 1,
            status ["clock"] => *v = TrafficStatus::Stalled,
            arrived ["clock"] => *v += 1,
            agents ["residents", "work"] => v.truncate(v.len() - 1),
            lanes ["initializer", "lanes"] => v.swap(0, 1),
            supply ["initializer", "production", "supply"] => *v = None,
            custody ["custody"] => *v = None,
            distance ["lanes"] => *v = None,
            work ["work"] => *v = Some(Work::default()),
            gathers ["residents"] => *v = Some("plot1".into()),
            handed ["residents"] => v.note(crate::traffic::employ::Handed {
                tick: 1,
                seat: 0,
                who: serde_json::from_str("\"mill.1\"").unwrap(),
            }),
            ; skip districts, pool, workers_last_tick, task_workers_last_tick, strikes
        }),
    );
    p.check(
        |t| &mut t.agents[1],
        fields!(Agent(v) {
            kind ["residents"] => *v = "stranger".parse().unwrap(),
            ready ["residents"] => *v = u64::MAX,
            lane ["residents"] => *v = Some(1),
            release ["residents"] => *v += 1,
            state ["residents"] => *v = State::Waiting,
            position ["residents"] => v.as_mut().unwrap().x += 0.01,
            level ["residents"] => *v = Some("ground".into()),
            wait_ticks ["residents"] => *v += 1,
            arrived_at ["residents"] => *v = Some(360),
            elapsed ["residents"] => *v -= 1,
            next ["residents"] => *v += 1,
            task ["work"] => *v = Some(Assignment::new(0)),
            off ["residents"] => *v = true,
            recall ["residents"] => *v = Some(crate::traffic::recall::Recall::new(crate::traffic::recall::Phase::Home)),
            moves ["residents"] => *v = Some(0),
            home ["residents"] => *v = Some("plot1".into()),
            free ["residents"] => *v = true,
            called ["residents"] => *v = Some(Box::new(crate::traffic::group::Called {
                group: 1,
                left: None,
                was_off: false,
            })),
            ; skip tail, walk, person, strike, fallen
        }),
    );
    p.check(
        |t| &mut t.lanes[0],
        fields!(Lane(v) {
            flow ["lanes"] => v.to = "bakery".into(),
            leg ["lanes"] => Arc::make_mut(v).forecast.points[1].x += 0.01,
            reverse ["lanes"] => Arc::make_mut(v.as_mut().unwrap()).forecast.size.x += 0.01,
            level_names [] => v.push("stale".into()),
            active ["lanes"] => *v -= 1,
            delivery ["lanes"] => *v = None,
            yield_to ["lanes"] => *v = Some(1),
            held ["lanes"] => *v = !*v,
            detour ["lanes"] => *v = diverted().traffic().unwrap().lanes[0].detour.clone(),
            manifest ["lanes"] => *v = None,
            trip ["lanes"] => *v += 1,
            returning ["lanes"] => *v = !*v,
            started_at ["lanes"] => *v += 1,
            arrived ["lanes"] => *v += 1,
            ready_at ["lanes"] => *v += 1,
            barred ["residents"] => *v = true,
            ; skip tails, yield_walker, hires
        }),
    );
    // A supply crew's initial identity is its home and roster, not the
    // mutable route or cargo. Ordinary flows below include every field.
    p.check(
        |t| &mut t.lanes[0].flow,
        fields!(Flow(v) {
            from ["initializer", "lanes"] => *v = "mill".into(),
            to ["lanes"] => *v = "bakery".into(),
            count ["initializer", "lanes"] => *v += 1,
            interval_ticks ["lanes"] => *v += 1,
            trips ["lanes"] => *v += 1,
            cargo ["lanes"] => *v = None,
            orders ["lanes"] => v.push(Order {
                job: "carry".into(),
                prepare_ticks: 1,
                unit_ticks: 1,
                units: 1,
            }),
        }),
    );
    p.check(
        |t| Arc::make_mut(&mut t.lanes[0].leg),
        fields!(Leg(v) {
            forecast ["lanes"] => v.size.x += 0.01,
            bounds ["lanes"] => v.0.x -= 0.01,
            corridor [] => {
                let other = diverted().traffic().unwrap().lanes[0].leg.corridor.clone();
                assert_ne!(*v, other);
                *v = other;
            },
            offsets ["lanes"] => v[1] += 0.01,
            ; skip trails, course, cause
        }),
    );
    p.check(
        |t| &mut Arc::make_mut(&mut t.lanes[0].leg).bounds.1,
        &[Case {
            field: "Leg.bounds.1",
            sections: &["lanes"],
            change: |hi: &mut glam::DVec3| hi.z += 0.01,
        }],
    );
    p.check(
        |t| t.lanes[0].delivery.as_mut().unwrap(),
        fields!(Delivery(v) {
            request ["lanes"] => *v = 1,
            credited ["lanes"] => *v += 1,
        }),
    );
    p.check(
        |t| t.lanes[0].manifest.as_mut().unwrap(),
        fields!(Manifest(v) {
            at_source ["lanes"] => *v += 1,
            carried ["lanes"] => *v -= 1,
            delivered ["lanes"] => *v += 1,
        }),
    );
    crate::motion::fingerprint_tests::check(p, |t| {
        &mut Arc::make_mut(&mut t.lanes[0].leg).forecast
    });
}

#[test]
fn fingerprint_tracks_split_membership_and_retained_leg() {
    use crate::traffic::migration::Tail;
    let mut s = session(include_str!("../../../../scenes/diversion.jsonl"));
    step(&mut s, 110);
    s.execute(
        serde_json::from_str(r#"{"op":"road_closure","id":"bridge","action":"close"}"#).unwrap(),
    )
    .unwrap();
    let p = Probe::new(&s);
    p.check(
        |t| &mut t.agents[0],
        &[Case {
            field: "Agent.tail",
            sections: &["lanes"],
            change: |a: &mut Agent| a.tail = None,
        }],
    );
    p.check(
        |t| &mut t.lanes[0].tails[0],
        fields!(Tail(v) {
            leg ["lanes"] => *v = None,
            remaining ["lanes"] => *v -= 1,
            count ["lanes"] => *v -= 1,
            distance_um ["lanes"] => *v += 1,
            traversal ["lanes"] => *v = Some(0),
            barred ["residents"] => *v = true,
        }),
    );
}

fn board(t: &mut Traffic) -> &mut Supply {
    t.supply.as_deref_mut().unwrap()
}

#[test]
fn fingerprint_tracks_each_supply_field() {
    let mut s = session(include_str!("../../../../scenes/production.jsonl"));
    step(&mut s, 360);
    let p = Probe::new(&s);
    p.check(
        board,
        fields!(Supply(v) {
            right_of_way ["initializer", "supply"] => *v = !*v,
            fair ["initializer", "supply"] => *v = !*v,
            initial_stock ["initializer"] => v.swap(0, 1),
            stock ["supply"] => v.swap(0, 1),
            requests ["initializer", "supply"] => v.swap(0, 1),
            production ["initializer", "production"] => v.swap(0, 1),
            next_due ["production"] => *v = Some(864),
            pending_output ["production"] => *v += 1,
            choices ["supply"] => v[0][0] = 1,
            released ["supply"] => v.push(Released {
                edit: 0,
                tick: 360,
                orders: vec![(0, 2, 1)],
                needs: vec![],
                stock: vec![(0, 5)],
            }),
            wake ["supply"] => *v = !*v,
            total ["supply"] => *v += 1,
            ; skip refuse_crew, scripted, rule_failures, rule_refusals, arrived,
                needs, eaters, unfed, works, next_need, misses, misses_dropped, lost,
                restocked, discarded, reopened
        }),
    );
    p.check(
        |t| &mut board(t).stock[0],
        fields!(Stock(v) {
            site ["supply"] => *v = "bakery".into(),
            good ["supply"] => *v = "fuel".into(),
            units ["supply"] => *v += 1,
        }),
    );
    p.check(
        |t| &mut board(t).initial_stock[0],
        fields!(Stock(v) {
            site ["initializer"] => *v = "bakery".into(),
            good ["initializer"] => *v = "fuel".into(),
            units ["initializer"] => *v += 1,
        }),
    );
    p.check(
        |t| &mut board(t).requests[0],
        fields!(Request(v) {
            demand ["supply"] => v.units += 1,
            unclaimed ["supply"] => *v -= 1,
            delivered ["supply"] => *v += 1,
            closed ["supply"] => *v = true,
            initial_units ["initializer"] => *v += 1,
            source ["supply"] => *v = 2,
            target ["supply"] => *v = 3,
            route ["supply"] => Arc::make_mut(&mut v.leg).forecast.points[1].z += 0.01,
            shut_by ["supply"] => *v = Some("wall-gate1".into()),
        }),
    );
    p.check(
        |t| &mut board(t).requests[0].demand,
        fields!(Demand(v) {
            from ["initializer", "supply"] => *v = "bakery".into(),
            to ["initializer", "supply"] => *v = "bakery".into(),
            good ["initializer", "supply"] => *v = "fuel".into(),
            units ["supply"] => *v += 1,
        }),
    );
    p.check(|t| &mut board(t).production[0], production::STATION_CASES);
    p.check(
        |t| &mut board(t).production[0].process,
        fields!(Process(v) {
            site ["initializer", "production"] => *v = "bakery".into(),
            inputs ["initializer", "production"] => v[0].units += 1,
            output ["initializer", "production"] => v.units += 1,
            batches ["initializer", "production"] => *v += 1,
            ticks ["initializer", "production"] => *v += 1,
            workers ["initializer", "production"] => *v = 1,
        }),
    );
    const AMOUNTS: &[Case<Amount>] = fields!(Amount(v) {
        good ["initializer", "production"] => *v = "fuel".into(),
        units ["initializer", "production"] => *v += 1,
    });
    p.check(|t| &mut board(t).production[0].process.inputs[0], AMOUNTS);
    p.check(|t| &mut board(t).production[0].process.output, AMOUNTS);
}

#[test]
fn fingerprint_tracks_each_flow_order_and_work_field() {
    let mut s = session(include_str!("../../../../scenes/shift.jsonl"));
    step(&mut s, 360);
    let p = Probe::new(&s);
    p.check(
        |t| &mut t.lanes[0].flow,
        fields!(Flow(v) {
            from ["initializer", "lanes"] => *v = "store".into(),
            to ["initializer", "lanes"] => *v = "store".into(),
            count ["initializer", "lanes"] => *v += 1,
            interval_ticks ["initializer", "lanes"] => *v += 1,
            trips ["initializer", "lanes"] => *v += 1,
            cargo ["initializer", "lanes"] => *v = Some(Cargo::Crate),
            orders ["initializer", "lanes"] => v.swap(0, 1),
        }),
    );
    p.check(
        |t| &mut t.lanes[0].flow.orders[0],
        fields!(Order(v) {
            job ["initializer", "lanes"] => *v = "bake".into(),
            prepare_ticks ["initializer", "lanes"] => *v += 1,
            unit_ticks ["initializer", "lanes"] => *v += 1,
            units ["initializer", "lanes"] => *v += 1,
        }),
    );
    p.check(
        |t| t.agents[0].task.as_mut().unwrap(),
        fields!(Assignment(v) {
            order ["work"] => *v = 1,
            phase ["work"] => *v = Phase::Working,
            units_done ["work"] => *v += 1,
            ticks_left ["work"] => *v += 1,
        }),
    );
    p.check(
        |t| t.work.as_mut().unwrap(),
        fields!(Work(v) {
            assigned ["work"] => *v -= 1,
            preparing ["work"] => *v += 1,
            working ["work"] => *v += 1,
            finished ["work"] => *v += 1,
            units_done ["work"] => *v += 1,
        }),
    );

    Probe::new(&diverted()).check(
        |t| t.lanes[0].detour.as_deref_mut().unwrap(),
        fields!(Detour(v) {
            avoid ["lanes"] => *v = "ridge".into(),
            original ["lanes"] => Arc::make_mut(v).forecast.points[1].x += 0.01,
        }),
    );
}

fn diverted() -> Session {
    session(concat!(
        include_str!("../../../../scenes/diversion.jsonl"),
        r#"{"op":"convoy","lane":0,"action":"hold"}
{"op":"convoy","lane":0,"action":{"avoid":"bridge"}}"#
    ))
}
