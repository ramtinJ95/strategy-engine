// Smoke from flues, over common.wgsl (see render::shaders::smoke).

// Mirrors Record in render/smoke.rs.
struct Flue {
    at: vec3f,
    level: f32,
    lead: f32,
    width: f32,
    pad: vec2f,
}
// Mirrors Room in render/smoke.rs: half its width, height and depth.
struct Room {
    middle: vec3f,
    width: f32,
    along: vec2f,
    height: f32,
    depth: f32,
}
struct Smoking {
    // The one looked into, with its roof off.
    room: Room,
    flues: array<Flue>,
}
@group(0) @binding(BIND_SMOKING) var<storage, read> smoking: Smoking;

// How much of the smoke at p to draw: none where the eye looks through it
// into the open room, all where it misses the room.
fn clear_of_room(p: vec3f, sight: vec3f) -> f32 {
    let room = smoking.room;
    if room.width == 0. {
        return 1.;
    }
    let half = vec3f(room.width, room.height, room.depth);
    let across = vec2f(-room.along.y, room.along.x);
    let q = p - room.middle;
    let start = vec3f(dot(q.xz, room.along), q.y, dot(q.xz, across));
    var way = vec3f(dot(sight.xz, room.along), sight.y, dot(sight.xz, across));
    way = select(way, vec3f(1e-6), abs(way) < vec3f(1e-6));
    let a = (-half - start) / way;
    let b = (half - start) / way;
    let first = min(a, b);
    let last = max(a, b);
    // Metres of the room along the line of sight.
    let through = min(last.x, min(last.y, last.z)) - max(first.x, max(first.y, first.z));
    return 1. - smoothstep(0., 1., through);
}

struct Puff {
    @builtin(position) clip: vec4f,
    // Across and up the picture from its middle, each to 1 at its rim.
    @location(0) at: vec2f,
    // How much of it is left, then what sets it apart from the others.
    @location(1) @interpolate(flat) own: vec2f,
    @location(2) p: vec3f,
    @location(3) @interpolate(flat) right: vec3f,
    @location(4) @interpolate(flat) up: vec3f,
    @location(5) @interpolate(flat) sight: vec3f,
}

@vertex fn puff(@builtin(vertex_index) corner: u32,
                @builtin(instance_index) index: u32) -> Puff {
    // Seconds a puff lasts. Divides MOTION_PERIOD.
    const LIFE = 8.;
    let flue = smoking.flues[index / PUFFS];
    const PERIOD = MOTION_PERIOD / LIFE * f32(PUFFS);
    // Puffs that have left it so far; the oldest is drawn first.
    let sent = (scene.seconds / LIFE + flue.lead * 7.) * f32(PUFFS);
    let after = f32(PUFFS - 1u - index % PUFFS);
    let turn = (after + fract(sent)) / f32(PUFFS);
    let age = turn * LIFE;
    let one = (floor(sent) - after + PERIOD) % PERIOD;
    let seed = vec2f(one * 0.37 + 0.3, flue.lead * 91. + 0.7);
    let own = vec2f(hash(seed), hash(seed.yx + 5.1));
    // Hot, it leaves fast; as it cools it only drifts.
    var p = flue.at + vec3f(0., 4.2 * (1. - exp(-age / 2.6)) + 0.35 * age, 0.);
    let loose = 1. - exp(-age / 1.5);
    p += vec3f(own.x - 0.5, 0., own.y - 0.5) * age * 0.22;
    var thin = 0.;
    if windy() {
        // It soon goes with the wind, as gusty as when it left the flue.
        let blow = scene.wind.xy * (1. + 0.6 * gust(flue.at.xz + scene.origin, scene.seconds - age));
        let push = blow * 0.5 * (age - 1.5 * loose);
        p += vec3f(push.x, 0., push.y);
        p.y -= min(length(blow) * 0.05, 0.25) * age;
        thin = length(blow) * 0.05;
    }
    let size = flue.width * 0.8 + (0.34 + 0.12 * own.x) * pow(age, 0.72);
    let rows = transpose(scene.view.columns);
    let right = normalize(rows[0].xyz);
    let up = normalize(rows[1].xyz);
    let sight = normalize(rows[2].xyz);
    let at = array(vec2f(-1., -1.), vec2f(1., -1.), vec2f(1., 1.), vec2f(-1., 1.))[corner];
    p += (right * at.x + up * at.y) * size;
    let left = smoothstep(0., 0.05, turn) * pow(1. - turn, 1.4) / (1. + thin * age);
    return Puff(clip(scene.view, p), at, vec2f(flue.level * left, own.x * 40. + own.y), p, right, up, sight);
}

@fragment fn shade_smoke(s: Puff) -> @location(0) vec4f {
    // Lumps that turn over slowly keep it from being a disc.
    let lump = noise(s.at * 1.7 + s.own.y) * 0.6 + noise(s.at * 4.1 - s.own.y) * 0.4;
    let d = length(s.at) + (lump - 0.5) * 0.7;
    let thick = 1. - smoothstep(0.25, 0.95, d);
    if thick <= 0. {
        discard;
    }
    let round = sqrt(max(1. - dot(s.at, s.at), 0.));
    let n = s.right * s.at.x + s.up * s.at.y - s.sight * round;
    let key = lighting();
    let sun = 0.4 + 0.6 * dot(n, key.direction);
    let lit = vec3f(0.62, 0.61, 0.6) * (key.ambient * (0.85 + 0.3 * n.y) + key.direct * max(sun, 0.) * 0.55);
    return vec4f(tone_map(lit * scene.exposure), 0.54 * thick * s.own.x * clear_of_room(s.p, s.sight));
}
