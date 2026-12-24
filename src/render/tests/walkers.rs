use super::*;
use crate::{Command, Reply, Session};
use glam::{Mat4, Vec2, Vec3, Vec3Swizzles};
use serde_json::json;
use std::collections::{HashMap, HashSet};

// Omit occluders, not either pass. Leave one actual bottom quad in the
// walker template; collapse every other triangle to a point.
struct Empty;

impl Scene for Empty {
    fn pages(&self) -> impl Iterator<Item = &Page> {
        std::iter::empty()
    }
    fn height_bounds(&self) -> [f32; 2] {
        [0., 9.]
    }
    fn last_upload(&self) -> StaticUpload {
        StaticUpload::default()
    }
}

fn send(s: &mut Session, input: serde_json::Value) {
    s.execute(serde_json::from_value(input).unwrap()).unwrap();
}

fn load_lines(lines: &str) -> Session {
    let mut s = Session::default();
    for line in lines.lines() {
        s.execute(serde_json::from_str(line).unwrap()).unwrap();
    }
    s
}

// Project four literal corners from the public pose. Check all
// interior and exterior pixels except a subpixel strip at the raster edge.
fn mask(r: &Renderer, texture: &gpu::Texture, matrix: Mat4, center: Vec3, [a, b]: [Vec3; 2]) {
    let shadow = texture.format() == DEPTH;
    let size = texture.width() as usize;
    let points = [a + b, b - a, -a - b, a - b].map(|d| {
        let p = matrix.transform_point3(center + d);
        Vec2::new(1. + p.x, 1. - p.y) * (size as f32 * 0.5)
    });
    let pixels = r.readback(texture).unwrap();
    let rows = points.into_iter().map(|p| p.y as usize);
    let rows = rows.clone().min().unwrap() - 1..=rows.max().unwrap() + 1;
    let mut checked = 0;
    for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        let hit = if shadow {
            f32::from_ne_bytes(*pixel) < 1.
        } else {
            pixel[..3] != [0; 3]
        };
        if !hit && !rows.contains(&(i / size)) {
            continue;
        }
        let p = Vec2::new((i % size) as f32, (i / size) as f32) + 0.5;
        let distance = (0..4)
            .map(|j| {
                let edge = (points[(j + 1) % 4] - points[j]).normalize();
                edge.perp_dot(p - points[j])
            })
            .fold(f32::INFINITY, f32::min);
        // <=0.2 px for quantisation at 256 px/m, plus MSAA sample offsets.
        let tolerance = if shadow { 0.1 } else { 0.8 };
        checked += usize::from(distance > tolerance);
        if distance.abs() > tolerance {
            assert_eq!(hit, distance > 0., "shadow={shadow} {p} {points:?}");
        }
    }
    assert!(checked > 8, "shadow={shadow} {checked} {points:?}");
}

fn face(
    r: &mut Renderer,
    c: Camera,
    frame: &Frame,
    mesh: &[BodyVertex],
    start: usize,
    center: Vec3,
    axes: [Vec3; 2],
) {
    let mut template = vec![mesh[start]; r.bodies[Load::UNKNOWN.0].len()];
    template[start..start + 6].copy_from_slice(&mesh[start..start + 6]);
    r.template = r
        .device
        .create_buffer_init(&gpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&template),
            usage: gpu::BufferUsages::VERTEX,
        });
    let target = r.target(c.size);
    let stats = r.draw(&Empty, c, &target, None, frame);
    assert_eq!(
        (stats.dynamic_upload_bytes, stats.draw_calls),
        (2 * 240 + 32, 2)
    );
    let [view, light] = c.matrices(Empty.height_bounds(), frame.light.direction);
    mask(r, &target.output, view, center, axes);
    mask(r, r.shadow.texture(), light, center, axes);
}

fn soles(r: &mut Renderer, s: &mut Session, along: Vec3, planted: bool) -> [Vec3; 2] {
    let Reply::Pose(pose) = s.execute(Command::Pose { id: 0 }).unwrap() else {
        unreachable!()
    };
    assert_eq!(pose.left.planted && pose.right.planted, planted);
    let p = pose.position.unwrap().as_vec3();
    let c = Camera {
        target: [p.x, p.z],
        target_y: p.y - 1.,
        span: 4.,
        size: [1024; 2],
        tilt: Some(40.),
        ..Camera::default()
    }
    .resolve()
    .unwrap();
    let mut frame = Frame::default();
    s.prepare_frame(&mut frame, c, s.world.height_bounds()[0]);
    frame.walkers.truncate(1);
    let first = frame.counts.iter().position(|&n| n > 0).unwrap();
    frame.counts.fill(0);
    frame.counts[first] = 1;
    let feet = [pose.left.position.as_vec3(), pose.right.position.as_vec3()];
    let (template, _) = Walker::templates();
    for (i, foot) in feet.into_iter().enumerate() {
        let start = i * 72 + 30; // last face of the first and third blocks
        face(
            r,
            c,
            &frame,
            &template,
            start,
            foot,
            [along * 0.045, along.cross(Vec3::Y) * 0.069],
        );
    }
    feet
}

#[test]
fn haul_attachments_follow_the_turn_and_blocked_door() {
    check_haul(None);
}

#[test]
#[ignore = "read back attachment colour and shadow; requires a wgpu adapter"]
fn haul_attachments_follow_the_turn_and_blocked_door_in_colour_and_shadow() {
    check_haul(Some(&mut Renderer::new().unwrap()));
}

// The fixture substitutes a small bar under the right hand for the
// loaded suffix. No tool variant, extra instance or draw in normal play.
fn check_haul(mut renderer: Option<&mut Renderer>) {
    let mut s = load_lines(include_str!("../../../scenes/village.jsonl"));
    send(
        &mut s,
        json!({"op":"traffic","flows":[{"from":"bakery","to":"mill","count":12,"interval_ticks":24,"cargo":"crate"}]}),
    );
    let (body, ranges) = Walker::templates();
    let pack = ranges[Load::EMPTY.0].len();
    let mut tool = body[..pack].to_vec();
    mesh::Socket::Hand(1.).block(
        &mut Mesh::default(),
        &mut tool,
        [0., -0.045, 0.09],
        [0.12, 0.09, 0.60],
        [220, 160, 40, 0],
    );
    // The bakery approach turns from east to north at 2.75 m (tick
    // 82.5). North across the stairs, east across the landing and into
    // the mill door. Use the actual public foot sample, not the instance.
    let mut previous = 0;
    for (tick, forward, carried) in [
        (82, Vec3::X, 4),
        (83, Vec3::NEG_Z, 4),
        (432, Vec3::NEG_Z, 10),
        (705, Vec3::X, 12),
        (1042, Vec3::X, 12),
        (1043, Vec3::X, 12),
        (1313, Vec3::X, 12),
    ] {
        s.execute(Command::Step {
            ticks: tick - previous,
        })
        .unwrap();
        previous = tick;
        let Reply::Pose(pose) = s.execute(Command::Pose { id: 0 }).unwrap() else {
            unreachable!()
        };
        let t = s.traffic().unwrap();
        let lead = t.resident(0).unwrap();
        assert!(lead.carrying);
        assert_eq!(
            lead.agent.state == crate::traffic::State::Blocked,
            tick >= 1043
        );
        if tick >= 1043 {
            assert_eq!(t.first_blocker().unwrap().part, Part::Door);
        }
        let m = t.shipments().next().unwrap().1;
        assert_eq!(
            (m.at_source, m.carried, m.delivered),
            (12 - carried, carried, 0)
        );
        let mut frame = Frame::default();
        s.prepare_frame(&mut frame, Camera::default().resolve().unwrap(), 0.);
        assert_eq!(frame.counts[Load::UNKNOWN.0], carried as usize);
        frame.counts[Load::UNKNOWN.0] = 1;
        frame.walkers.truncate(1);
        let p = pose.position.unwrap().as_vec3();
        let c = Camera {
            target: [p.x, p.z],
            target_y: p.y,
            span: 4.,
            size: [1024; 2],
            tilt: Some(40.),
            ..Camera::default()
        }
        .resolve()
        .unwrap();
        let side = forward.cross(Vec3::Y);
        let torso = p + Vec3::Y * (0.01 * 1.8);
        let crate_center = torso + Vec3::Y * (0.09 * 1.8) - forward * (0.35 * 0.6);
        let swing = (pose.left.position - pose.right.position)
            .as_vec3()
            .dot(forward)
            * 0.25;
        // Opposite arm weights. Both hands end 0.11 body heights below centre.
        let hand =
            |sign: f32| p - Vec3::Y * (0.11 * 1.8) + (side * (0.34 * 0.6) + forward * swing) * sign;
        // Torso-local bottom = socket offset minus half the block height.
        // Horizontal half extents are the template dimensions × 0.6 / 2.
        let bottom = |x: f32, y: f32, z: f32| {
            torso + side * (x * 0.6) + Vec3::Y * (y * 1.8) + forward * (z * 0.6)
        };
        for (mesh, block, center, half_width, half_depth) in [
            (&body, 4 * 36, torso - Vec3::Y * 0.378, 0.186, 0.132),
            (&body, pack, crate_center - Vec3::Y * 0.288, 0.237, 0.075),
            (
                &body,
                pack + 36,
                bottom(0., 0.255 - 0.0175, -0.35),
                0.243,
                0.081,
            ),
            (
                &body,
                pack + 72,
                bottom(-0.245, 0.10 - 0.18, -0.35),
                0.0264,
                0.087,
            ),
            (
                &body,
                pack + 108,
                bottom(0.245, 0.10 - 0.18, -0.35),
                0.0264,
                0.087,
            ),
            (
                &body,
                pack + 144,
                bottom(0., 0.11 - 0.016, -0.49),
                0.234,
                0.0105,
            ),
            (&body, 36, hand(-1.), 0.045, 0.066),
            (&body, 108, hand(1.), 0.045, 0.066),
            (
                &tool,
                pack,
                hand(1.) - Vec3::Y * 0.162 + forward * 0.054,
                0.036,
                0.18,
            ),
        ] {
            let start = block + 30;
            let axes = [forward * half_depth, side * half_width];
            // The -Y quad uses triangles ABC and ACD. Project the four
            // uploaded corners with the non-ankle branch of WGSL pose().
            for (i, u, v) in [(0, -1., -1.), (1, 1., -1.), (2, 1., 1.), (5, -1., 1.)] {
                let [x, y, z, _, _, arm, _, _]: [f32; 8] = bytemuck::cast(mesh[start + i]);
                let actual =
                    p + side * (x * 0.6) + Vec3::Y * (y * 1.8) + forward * (z * 0.6 + arm * swing);
                let expected = center + axes[1] * u + axes[0] * v;
                assert!(
                    c.project(actual).distance(c.project(expected)) < 0.001,
                    "tick {tick}, block {block}, corner {i}: {actual} vs {expected}"
                );
            }
            if let Some(r) = renderer.as_deref_mut() {
                face(r, c, &frame, mesh, start, center, axes);
            }
        }
    }
}

#[test]
fn street_loads_follow_pickup_and_handoff() {
    let mut s = load_lines(include_str!("../../../scenes/production.jsonl"));
    let mut frame = Frame::default();
    for (ticks, load, people) in [
        (400, Load::for_good("grain"), 2),
        (400, Load::EMPTY, 2),
        (800, Load::for_good("flour"), 1),
        (2400, Load::for_good("bread"), 2),
    ] {
        s.execute(Command::Step { ticks }).unwrap();
        s.prepare_frame(&mut frame, Camera::default().resolve().unwrap(), 0.);
        assert_eq!((frame.len(), frame.counts[load.0]), (people, people));
    }
    let timber = load_lines(include_str!("../../../scenes/supply.jsonl"));
    timber.prepare_frame(&mut frame, Camera::default().resolve().unwrap(), 0.);
    assert_eq!(frame.counts[Load::for_good("timber").0], 1);
    // A good is data: weapons need only their recipe to leave the forge on
    // a carrier's back, ride the cart road in a bed and reach the store.
    let weapons = Load::for_good("weapons");
    assert_ne!(weapons, Load::UNKNOWN);
    let mut s = load_lines(include_str!("../../../scenes/armoury.jsonl"));
    let look = |s: &Session, frame: &mut Frame| {
        let p = s.traffic().unwrap().agents[0].position.unwrap().as_vec3();
        let camera = Camera {
            target: [p.x, p.z],
            target_y: p.y,
            span: 40.,
            ..Camera::default()
        };
        s.prepare_frame(frame, camera.resolve().unwrap(), 0.);
    };
    while s.traffic().unwrap().agents[0].position.is_none() {
        s.execute(Command::Step { ticks: 1 }).unwrap();
    }
    look(&s, &mut frame);
    assert_eq!(frame.counts[weapons.0], 1);
    s.execute(Command::Step { ticks: 800 }).unwrap();
    look(&s, &mut frame);
    assert_eq!((frame.carts.len(), frame.cart_counts[weapons.0]), (1, 1));
    s.execute(Command::Step { ticks: 3600 }).unwrap();
    assert_eq!(s.traffic().unwrap().census().supply.unwrap().delivered, 1);
}

#[test]
fn a_hauling_crew_pulls_its_load_in_a_cart_only_on_the_cart_road() {
    let scene = include_str!("../../../scenes/cart-road.jsonl");
    let mut frame = Frame::default();
    let look = |s: &Session, frame: &mut Frame| {
        let p = s.traffic().unwrap().agents[0].position.unwrap().as_vec3();
        let camera = Camera {
            target: [p.x, p.z],
            target_y: p.y,
            span: 40.,
            ..Camera::default()
        };
        s.prepare_frame(frame, camera.resolve().unwrap(), 0.);
        p
    };
    let (cart, vehicle) = crate::kit::vehicles::VEHICLES
        .on(crate::routes::Ribbon::Cart)
        .unwrap();
    let grain = Load::for_good("grain");
    // The cart is rigid: its axle stays exactly a hitch from the puller's
    // centre, it points at the puller, and the puller faces along its shafts.
    let hitched = |frame: &Frame, puller: Vec3| {
        assert_eq!((frame.len(), frame.counts[Load::hauling(cart).0]), (1, 1));
        let run = cart * Load::count() + grain.0;
        assert_eq!((frame.carts.len(), frame.cart_counts[run]), (1, 1));
        let bytes = bytemuck::bytes_of(&frame.carts[0]);
        let [x, y, z, _, _, r]: [f32; 6] = bytemuck::pod_read_unaligned(&bytes[..24]);
        let [fx, fy, fz, _]: [i16; 4] = bytemuck::pod_read_unaligned(&bytes[12..20]);
        let axle = Vec3::new(x, y + 0.9, z);
        let shafts = puller - axle;
        assert!(
            (shafts.length() - vehicle.hitch as f32).abs() < 1e-3,
            "{shafts}"
        );
        let forward = Vec3::new(fx.into(), fy.into(), fz.into()) / 32767.;
        assert!(forward.angle_between(shafts) < 1e-3);
        let walker = bytemuck::bytes_of(&frame.walkers[0]);
        let [hx, hz]: [i16; 2] = bytemuck::pod_read_unaligned(&walker[16..20]);
        let facing = Vec2::new(hx.into(), hz.into());
        assert!(facing.angle_to(Vec2::new(shafts.x, shafts.z)).abs() < 1e-3);
        r
    };
    // Tick by tick the wheels turn by the axle's travel along the body:
    // continuous through every bend, and backwards while the axle backs up.
    // On this legal road the drawn axle stays on the ribbon, run on
    // straight past both ends where the cart is hitched and unhitched.
    let on_ribbon = |s: &Session, axle: Vec3| {
        let road = &s.world.roads["climb"];
        let ends = |a: glam::DVec2, b: glam::DVec2| a + (a - b).normalize() * vehicle.hitch;
        let line: Vec<_> = std::iter::once(ends(road[0], road[1]))
            .chain(road.iter().copied())
            .chain([ends(road[road.len() - 1], road[road.len() - 2])])
            .collect();
        let at = glam::DVec2::new(axle.x.into(), axle.z.into());
        let off = crate::routes::closest(at, &line).distance(at);
        assert!(
            off <= crate::routes::CART_WIDTH * 0.5 + 1e-4,
            "axle {off} m off"
        );
    };
    let roll = |s: &mut Session, frame: &mut Frame, ticks: u32| {
        let mut last: Option<(Vec3, f32)> = None;
        let mut backed = 0.;
        let mut lateral: Option<f32> = None;
        for _ in 0..ticks {
            s.execute(Command::Step { ticks: 1 }).unwrap();
            let puller = look(s, frame);
            let r = hitched(frame, puller);
            let bytes = &bytemuck::bytes_of(&frame.carts[0])[..12];
            let axle = Vec3::from(bytemuck::pod_read_unaligned::<[f32; 3]>(bytes));
            on_ribbon(s, axle);
            if let Some((before, rolled)) = last {
                let along = (axle - before).dot((puller - axle - Vec3::Y * 0.9).normalize());
                assert!((r - rolled - along).abs() < 1e-3, "{rolled} {r} {along}");
                backed += along.min(0.);
                // Across the body the axle drifts smoothly from tick to
                // tick: a snap onto a different integration would jump.
                let across = (axle - before)
                    .xz()
                    .perp_dot((puller - axle).xz().normalize());
                if let Some(was) = lateral {
                    assert!(
                        (across - was).abs() < 1e-3,
                        "axle snapped {was} -> {across}"
                    );
                }
                lateral = Some(across);
            }
            last = Some((axle, r));
        }
        backed
    };
    let mut s = load_lines(scene);
    // Leaving the store door the grain is still on the carrier's back.
    while s.traffic().unwrap().agents[0].position.is_none() {
        s.execute(Command::Step { ticks: 1 }).unwrap();
    }
    look(&s, &mut frame);
    assert_eq!(frame.counts[grain.0], 1);
    assert!(frame.carts.is_empty());
    // Up the cart road, through its bends, the same grain rides in a cart.
    while frame.carts.is_empty() {
        s.execute(Command::Step { ticks: 1 }).unwrap();
        look(&s, &mut frame);
    }
    roll(&mut s, &mut frame, 1800);
    // With only ambient light, framing the cart's tail with its puller
    // off screen still draws it: culling uses the vehicle's measured reach.
    let mut s = load_lines(scene);
    s.execute(Command::Step { ticks: 300 }).unwrap();
    send(&mut s, json!({"op":"hold","quantity":"sun","value":0}));
    let camera = Camera {
        target: [9.49, 8.],
        target_y: s.traffic().unwrap().agents[0].position.unwrap().y as f32,
        yaw: 0.,
        tilt: Some(50.),
        span: 4.,
        ..Camera::default()
    };
    s.prepare_frame(&mut frame, camera.resolve().unwrap(), 0.);
    assert_eq!(frame.carts.len(), 1);
    // A hairpin, which is still a legal road.
    let bend = scene.replace("[[7,8],[19,8],", "[[7,8],[15,8],[15,14],[19,8],");
    // Through a short jog the cart stays on the ribbon, and its axle backs
    // up for a while as the puller turns back and round.
    let jog = scene.replace("[[7,8],[19,8],", "[[7,8],[9,8],[8.5,8.5],[9.5,8],[19,8],");
    // A road that runs right up to the mill door.
    let door = scene.replace("[98,-18]]", "[99.5,-18]]");
    let mut s = load_lines(&jog);
    look(&s, &mut frame);
    while frame.carts.is_empty() {
        s.execute(Command::Step { ticks: 1 }).unwrap();
        look(&s, &mut frame);
    }
    assert!(roll(&mut s, &mut frame, 300) < -0.1);
    // A crew hauls its sacks in as many carts as their beds need: each
    // cart's puller goes first and the rest walk in line behind it. Every
    // member is drawn where its own travel puts it, so nobody jumps at
    // the road's ends, at its bends, or when the one ahead leaves it, and
    // nobody ever stands inside a cart.
    let crew_on = |scene: &str, n: u32| {
        let scene = scene.replace(r#""count":1}"#, &format!(r#""count":{n}}}"#));
        load_lines(&scene.replace(r#""units":1}"#, &format!(r#""units":{n}}}"#)))
    };
    let crew = |n: u32| crew_on(scene, n);
    let [low, high] = crate::render::mesh::footprint(vehicle);
    // Nobody stands inside a cart's footprint and carts never touch.
    let clear = |frame: &Frame| {
        let flat = |b: &[u8]| {
            let [x, _, z]: [f32; 3] = bytemuck::pod_read_unaligned(&b[..12]);
            Vec2::new(x, z)
        };
        // Each cart's axle and the directions across and along its body.
        let carts: Vec<_> = (frame.carts.iter())
            .map(|c| {
                let b = bytemuck::bytes_of(c);
                let [fx, _, fz, _]: [i16; 4] = bytemuck::pod_read_unaligned(&b[12..20]);
                let along = Vec2::new(fx.into(), fz.into()).normalize();
                (flat(b), along.perp(), along)
            })
            .collect();
        let local = |(axle, x, z): (Vec2, Vec2, Vec2), p: Vec2| {
            Vec2::new((p - axle).dot(x), (p - axle).dot(z))
        };
        let outside = |l: Vec2| l.distance(l.clamp(low, high));
        for &cart in &carts {
            for w in &frame.walkers {
                let l = local(cart, flat(bytemuck::bytes_of(w)));
                if l.distance(Vec2::new(0., vehicle.hitch as f32)) < 1e-2 {
                    continue; // its puller, at the shafts
                }
                assert!(
                    outside(l) > 0.3,
                    "a walker {} m inside a cart at {l}",
                    outside(l)
                );
            }
            // Corners and edge middles of this cart, in every other cart.
            for k in 0..9 {
                let l = low + (high - low) * Vec2::new((k % 3) as f32, (k / 3) as f32) * 0.5;
                let p = cart.0 + cart.1 * l.x + cart.2 * l.y;
                for &other in carts.iter().filter(|o| o.0 != cart.0) {
                    assert!(outside(local(other, p)) > 0., "carts touch");
                }
            }
        }
    };
    // Over a round trip: the most carts drawn at once, the farthest any
    // walker is drawn moving in one tick, and how often one came or went.
    let walk = |s: &mut Session, frame: &mut Frame| {
        let n = s.traffic().unwrap().agents.len();
        let outfit = |id: usize| crate::Kind::default().roll_outfit(id);
        assert_eq!((0..n).map(outfit).collect::<HashSet<_>>().len(), n);
        // Where the simulation lets residents out and takes them in.
        let mut doors = Vec::new();
        let mut sim: Vec<Option<glam::DVec3>> = vec![None; n];
        let mut seen = Vec::new();
        let mut last = HashMap::new();
        let (mut most, mut fastest) = (0, 0f32);
        let mut middle = glam::DVec3::ZERO;
        for _ in 0..8000 {
            s.execute(Command::Step { ticks: 1 }).unwrap();
            let traffic = s.traffic().unwrap();
            for (was, a) in sim.iter_mut().zip(&traffic.agents) {
                if was.is_some() != a.position.is_some() {
                    doors.push(a.position.or(*was).unwrap().as_vec3());
                }
                *was = a.position;
            }
            let on: Vec<_> = (traffic.agents.iter()).filter_map(|a| a.position).collect();
            if !on.is_empty() {
                middle = on.iter().sum::<glam::DVec3>() / on.len() as f64;
            }
            let camera = Camera {
                target: [middle.x as f32, middle.z as f32],
                target_y: middle.y as f32,
                // Wide enough for a crew strung out round a hairpin.
                span: 240.,
                ..Camera::default()
            };
            s.prepare_frame(frame, camera.resolve().unwrap(), 0.);
            clear(frame);
            most = most.max(frame.carts.len());
            let now: HashMap<_, _> = (frame.walkers.iter())
                .map(|w| {
                    let b = bytemuck::bytes_of(w);
                    let p: [f32; 3] = bytemuck::pod_read_unaligned(&b[..12]);
                    (
                        bytemuck::pod_read_unaligned::<u32>(&b[20..24]),
                        Vec3::from(p),
                    )
                })
                .collect();
            for (who, p) in &now {
                match last.get(who) {
                    Some(before) => fastest = fastest.max(p.distance(*before)),
                    None => seen.push(*p),
                }
            }
            seen.extend(
                last.iter()
                    .filter(|(w, _)| !now.contains_key(*w))
                    .map(|(_, p)| *p),
            );
            last = now;
        }
        // Each walker comes out of the door it sets off from and goes into
        // the one it arrives at, nowhere else.
        for p in &seen {
            let door = doors
                .iter()
                .map(|d| d.xz().distance(p.xz()))
                .fold(f32::MAX, f32::min);
            assert!(door < 0.3, "a walker came or went {door} m from a door");
        }
        (most, fastest, seen.len())
    };
    // Over the whole round trip nobody jumps: a walker moves at most two
    // and a half strides a tick while it catches up after the road. Round
    // the hairpin the crew spreads out farther and stays clear; the
    // simulation stalls it there, so it never reaches a door.
    let stride = 2. / 60.;
    for (scene, n, doors) in [
        (scene, 4, 16),
        (scene, 6, 24),
        (&*bend, 6, 0),
        (&*door, 6, 24),
    ] {
        let (most, step, comings) = walk(&mut crew_on(scene, n), &mut frame);
        assert_eq!(most, 2);
        assert!(comings >= doors, "{comings} comings and goings");
        assert!(step < 2.5 * stride, "a {step} m step");
    }
    // Released before pickup, one of four leaves three: one cart's worth.
    let mut s = crew(4);
    send(&mut s, json!({"op":"reassign","resident":1}));
    let (most, _, comings) = walk(&mut s, &mut frame);
    assert!(
        most == 1 && comings >= 12,
        "{most} carts, {comings} comings and goings"
    );
    // Held on the road, a crew of four stands still in its two carts.
    let mut s = crew(4);
    s.execute(Command::Step { ticks: 1200 }).unwrap();
    send(&mut s, json!({"op":"convoy","lane":0,"action":"hold"}));
    s.execute(Command::Step { ticks: 300 }).unwrap();
    look(&s, &mut frame);
    let counts = |f: &Frame| [f.carts.len(), f.counts[Load::hauling(cart).0], f.counts[0]];
    assert_eq!(counts(&frame), [2, 2, 2]);
    clear(&frame);
    let held = (frame.walkers.clone(), frame.carts.clone());
    s.execute(Command::Step { ticks: 60 }).unwrap();
    look(&s, &mut frame);
    assert!(held == (frame.walkers.clone(), frame.carts.clone()));
}

#[test]
fn missing_page_preserves_the_other_residents_outfits() {
    let mut s = load_lines(include_str!("../../../scenes/shuttle.jsonl"));
    s.execute(Command::Step { ticks: 640 }).unwrap();
    let camera = Camera::default().resolve().unwrap();
    let mut full = Frame::default();
    s.prepare_frame(&mut full, camera, 0.);
    assert_eq!(full.len(), 4);
    // Simulate the first carrier's page being absent from the stream.
    let traffic = s.traffic().unwrap();
    let mut partial = Frame::default();
    traffic.poses_on(
        |p| (Some(p) != traffic.agents[0].position).then_some(&s.world),
        |_| false,
        &mut partial,
        camera,
        0.,
    );
    assert!(partial.walkers == full.walkers[1..]);
}

#[test]
fn attachments_leave_with_the_manifest_before_the_empty_return() {
    let mut s = load_lines(include_str!("../../../scenes/shuttle.jsonl"));
    // R1 cannot leave until tick 30. Its crate is still at the source.
    let queued = s.traffic().unwrap().resident(1).unwrap();
    assert_eq!(queued.agent.state, crate::traffic::State::Queued);
    assert!(!queued.carrying);
    let mut frame = Frame::default();
    for (ticks, carried, delivered) in [(640, 4, 0), (1380, 0, 4), (920, 4, 4)] {
        s.execute(Command::Step { ticks }).unwrap();
        s.prepare_frame(&mut frame, Camera::default().resolve().unwrap(), 0.);
        let t = s.traffic().unwrap();
        let m = t.shipments().next().unwrap().1;
        assert_eq!((m.carried, m.delivered), (carried, delivered));
        assert_eq!(
            (frame.len(), frame.counts[Load::UNKNOWN.0]),
            (4, carried as usize)
        );
        for id in 0..4 {
            let resident = t.resident(id).unwrap();
            assert_eq!(resident.returning, carried == 0);
            assert_eq!(resident.carrying, carried != 0);
        }
    }
}

#[test]
#[ignore = "read back colour and depth; requires a wgpu adapter"]
fn walker_soles_follow_pose_in_both_passes() {
    let mut r = Renderer::new().unwrap();
    let ridge = include_str!("../../../scenes/ridge.jsonl")
        .lines()
        .next()
        .unwrap();
    let hill = include_str!("../../../scenes/hill-road.jsonl")
        .lines()
        .next()
        .unwrap();
    for (from, to, tick, direction) in [
        ("north", "east", 1620, Vec3::NEG_Z),
        ("east", "north", 972, Vec3::Z),
        ("west", "east", 972, Vec3::X),
    ] {
        let mut s = if from == "west" {
            load_lines(hill)
        } else {
            load_lines(&format!(
                "{ridge}\n{}",
                include_str!("../../../tests/terrain/layered-roads.jsonl")
            ))
        };
        send(
            &mut s,
            json!({"op":"traffic","flows":[{"from":from,"to":to,"count":1,"interval_ticks":24}]}),
        );
        s.execute(Command::Step { ticks: tick }).unwrap();
        let start = soles(&mut r, &mut s, direction, true);
        s.execute(Command::Step { ticks: 3 }).unwrap();
        let swing = soles(&mut r, &mut s, direction, false);
        send(&mut s, json!({"op":"convoy","lane":0,"action":"hold"}));
        s.execute(Command::Step { ticks: 11 }).unwrap();
        let held = soles(&mut r, &mut s, direction, true);
        assert!((0..2).any(|i| start[i] == swing[i] && held[i] == swing[i]));
        // At three ticks the step fraction is 5/12: only the lift settles.
        assert!(
            (0..2).any(|i| (swing[i] - held[i]).distance(Vec3::Y * (0.28 * 5. * 7. / 144.)) < 1e-6)
        );
    }
    let mut turn = Session::default();
    send(
        &mut turn,
        json!({"op":"travel","route":{"points":[[0,0],[1,0],[1,1]]},"speed":2,"width":0.6,"height":1.8}),
    );
    turn.execute(Command::Step { ticks: 29 }).unwrap();
    let [left, _] = soles(&mut r, &mut turn, Vec3::X, false);
    assert_eq!(left, Vec3::new(1.096, 0., 0.08));
    let mut loaded = load_lines(include_str!("../../../scenes/shuttle.jsonl"));
    loaded.execute(Command::Step { ticks: 640 }).unwrap();
    let [left, right] = soles(&mut r, &mut loaded, Vec3::NEG_Z, false);
    assert_eq!([left.x, right.x], [-1.128, -0.872]);
}

#[test]
#[ignore = "draw both variants and avenues; requires a wgpu adapter"]
fn walker_budget_and_visible_order() {
    let mut r = Renderer::new().unwrap();
    let mut mixed = load_lines(
        include_str!("../../../scenes/ridge.jsonl")
            .lines()
            .next()
            .unwrap(),
    );
    send(
        &mut mixed,
        json!({"op":"traffic","flows":[
            {"from":"north","to":"south","count":1,"interval_ticks":24},
            {"from":"west","to":"east","count":2,"interval_ticks":36,"cargo":"crate"}
        ]}),
    );
    mixed.execute(Command::Step { ticks: 120 }).unwrap();
    let mut avenues = load_lines(include_str!("../../../scenes/avenues.jsonl"));
    avenues.execute(Command::Step { ticks: 3200 }).unwrap();
    for (s, span, yaw, n, loaded, draws) in [
        (&mixed, 44., 338., 3, 2, 4),
        (&avenues, 44., 338., 597, 0, 2),
        (&avenues, 426.5, 90., 8192, 0, 2),
    ] {
        let c = Camera {
            size: [916, 740],
            span,
            yaw,
            ..Camera::default()
        }
        .resolve()
        .unwrap();
        let mut frame = Frame::default();
        s.prepare_frame(&mut frame, c, 0.);
        assert_eq!((frame.len(), frame.counts[Load::UNKNOWN.0]), (n, loaded));
        let agents = &s.traffic().unwrap().agents;
        let expected = agents
            .iter()
            .map(|a| a.position.unwrap().as_vec3())
            .filter(|&p| {
                // Independent noon test in pixels, including the shadow margin.
                let delta = (c.project(p) - Vec2::new(458., 370.)).abs();
                (delta - Vec2::new(458., 370.)).max_element()
                    <= (2. + 1.4 * (p.y + 1.)) * 916. / span
            });
        // The bare walk is the first run, so here runs keep agent order.
        let centers: Vec<_> = expected.collect();
        assert_eq!(centers.len(), n);
        for (walker, p) in frame.walkers.iter().zip(centers) {
            assert_eq!(
                &bytemuck::bytes_of(walker)[..12],
                bytemuck::bytes_of(&p.to_array())
            );
        }
        let target = r.target(c.size);
        let stats = r.draw(&Empty, c, &target, None, &frame);
        assert_eq!(stats.dynamic_upload_bytes, 2 * 240 + 32 * n as u64);
        assert_eq!(stats.draw_calls, draws);
        let triangles = r.bodies[Load::EMPTY.0].len() / 3;
        assert_eq!(stats.triangles, 2 * (triangles * n + 132 * loaded) as u64);
        if loaded == 0 {
            let g = r.upload(&s.world, None).unwrap();
            let total = r.draw(&g, c, &target, None, &frame);
            // Each page of buildings draws its hearths' fire in both passes.
            let measured = if n == 8192 { 72 } else { 18 };
            assert!(total.draw_calls <= super::budget(measured), "{total:?}");
        }
    }
}
