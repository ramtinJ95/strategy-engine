use super::*;
use crate::{
    Part, Traffic,
    fingerprint::tests::{Case, Probe, fields},
};

pub(crate) fn check(mut p: Probe<'_>, leg: fn(&mut Traffic) -> &mut Motion) {
    // Populate optional contacts and transitions so their private fields can
    // be probed too. These are comparison inputs, never stepped.
    let m = leg(&mut p.traffic);
    m.levels.changes.push(Change {
        start: 0,
        level: "ground".into(),
        boundary: Boundary::Grade(Bounds::segment([0., 0.].into(), [1., 1.].into())),
    });
    m.stop = Some(Box::new(Stop {
        next: 1,
        hit: Hit {
            site: "store".into(),
            part: Part::Door,
            level: None,
            position: m.points[0],
            distance: 0.1,
        },
    }));
    p.check(
        leg,
        fields!(Motion(v) {
            tick ["lanes"] => *v += 1,
            speed ["lanes"] => *v += 0.1,
            size ["lanes"] => v.x += 0.01,
            between ["lanes"] => v.as_mut().unwrap().swap(0, 1),
            points ["lanes"] => v[1].z += 0.01,
            position ["lanes"] => v.y += 0.01,
            level ["lanes"] => *v = Some("ground".into()),
            levels ["lanes"] => v.has_grade = !v.has_grade,
            distance ["lanes"] => *v += 0.01,
            status ["lanes"] => *v = MotionStatus::Moving,
            next ["lanes"] => *v -= 1,
            leg_start ["lanes"] => *v += 0.01,
            stop ["lanes"] => *v = None,
            ; skip cart_road
        }),
    );
    p.check(
        |t| &mut leg(t).levels,
        fields!(Levels(v) {
            changes ["lanes"] => v.clear(),
            has_grade ["lanes"] => *v = !*v,
        }),
    );
    p.check(
        |t| leg(t).levels.changes.last_mut().unwrap(),
        fields!(Change(v) {
            start ["lanes"] => *v += 1,
            level ["lanes"] => *v = "ridge".into(),
            boundary ["lanes"] => *v = Boundary::Stairs { up: true },
        }),
    );
    p.check(
        |t| {
            let Boundary::Grade(bounds) = &mut leg(t).levels.changes.last_mut().unwrap().boundary
            else {
                unreachable!()
            };
            bounds
        },
        fields!(Bounds(v) {
            min ["lanes"] => v.x -= 0.01,
            max ["lanes"] => v.y += 0.01,
        }),
    );
    p.check(
        |t| leg(t).stop.as_deref_mut().unwrap(),
        fields!(Stop(v) {
            next ["lanes"] => *v += 1,
            hit ["lanes"] => v.distance += 0.01,
        }),
    );
    p.check(
        |t| &mut leg(t).stop.as_mut().unwrap().hit,
        fields!(Hit(v) {
            site ["lanes"] => *v = "mill".into(),
            part ["lanes"] => *v = Part::Wall,
            level ["lanes"] => *v = Some("ground".into()),
            position ["lanes"] => v.x += 0.01,
            distance ["lanes"] => *v += 0.01,
        }),
    );

    // Keep the variant tags fixed and vary only the payloads.
    let m = leg(&mut p.traffic);
    m.levels.changes.last_mut().unwrap().boundary = Boundary::Stairs { up: true };
    m.status = MotionStatus::Blocked {
        hit: m.stop.take().unwrap().hit,
    };
    p.check(
        leg,
        &[
            Case {
                field: "Boundary::Stairs.up",
                sections: &["lanes"],
                change: |m: &mut Motion| {
                    let Boundary::Stairs { up } =
                        &mut m.levels.changes.last_mut().unwrap().boundary
                    else {
                        unreachable!()
                    };
                    *up = false;
                },
            },
            Case {
                field: "MotionStatus::Blocked.hit",
                sections: &["lanes"],
                change: |m: &mut Motion| {
                    let MotionStatus::Blocked { hit } = &mut m.status else {
                        unreachable!()
                    };
                    hit.distance += 0.01;
                },
            },
        ],
    );
}
