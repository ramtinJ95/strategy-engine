// Appended to settlement.wgsl (see render::rain::shader).

struct Streak {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) lit: vec3f,
    // Across the streak from -1 to 1, and up it from 0 to 1.
    @location(1) at: vec2f,
}

// What the lamps in the open add to a drop.
fn drop_light(p: vec3f) -> vec3f {
    var sum = vec3f(0.);
    if !effect(128u) {
        return sum;
    }
    let spot = (p.xz - lamps.low) / lamps.side;
    if any(spot < vec2f(0.)) || any(spot >= vec2f(f32(LAMP_GRID))) {
        return sum;
    }
    let cell = vec2u(spot);
    let place = cell.y * LAMP_GRID + cell.x;
    for (var i = 0u; i < LAMP_CELL; i++) {
        let index = (lamps.cells[place][i / 16u][i / 4u % 4u] >> (8u * (i % 4u))) & 255u;
        if index == 255u {
            break;
        }
        let lamp = lamps.lights[index];
        if lamp.walls > 0u {
            continue;
        }
        let way = lamp.at - p;
        let near = max(0., 1. - dot(way, way) / (lamp.reach * lamp.reach));
        sum += lamp.light * (near * near / (dot(way, way) + 1.));
    }
    return sum;
}

@vertex fn streak(@builtin(vertex_index) corner: u32,
                  @builtin(instance_index) drop: u32) -> Streak {
    // Metres a second (environment::RAIN_FALL). A drop crosses the air in a
    // time that divides
    // render::MOTION_PERIOD, as the square's side is a power of two.
    const SPEED = 16.;
    let rows = transpose(scene.view.columns);
    let across = rows[0].xyz;
    let span = 2. / length(across);
    // Mirror render::rain::square.
    let square = exp2(ceil(log2(max(span * 2., 16.)) - 1e-4));
    let high = square * 0.25;
    let turn = high / SPEED;
    let clock = scene.seconds / turn + hash(vec2f(f32(drop) * 0.731, 3.7));
    let fall = floor(clock) % (1024. / turn);
    let seed = vec2f(f32(drop) * 0.317 + 0.5, fall * 1.13 + 0.7);
    let spot = vec2f(hash(seed), hash(seed.yx + 17.3));
    // The camera target, then the middle of the air the view looks through.
    let down = rows[2].xyz;
    let target_point = -across * rows[0].w / dot(across, across)
        - rows[1].xyz * rows[1].w / dot(rows[1].xyz, rows[1].xyz)
        + down * (scene.scatter.w - rows[2].w) / dot(down, down);
    let eye = -normalize(down);
    let middle = leaning(target_point + eye / max(eye.y, 0.3) * high * 0.5).xz;
    // Fixed to the ground, so a moving view passes through the same rain. It
    // is a place on the rain map, whose surface there the drop lands on.
    let ground = middle + (fract(spot - (middle + scene.origin) / square + 0.5) - 0.5) * square;
    let map = transpose(sky.light.columns);
    let uv = clip(sky.light, vec3f(ground.x, 0., ground.y)).xy * vec2f(0.5, -0.5) + 0.5;
    var floor_y = target_point.y;
    if all(uv >= vec2f(0.)) && all(uv < vec2f(1.)) {
        let size = vec2f(textureDimensions(rain_map));
        floor_y = (map[2].w - textureLoad(rain_map, vec2i(uv * size), 0)) / -map[2].y;
    }
    // It comes down the wind it met on its way in, stronger in a gust.
    var lean = scene.lean.xy;
    let lands = ground - lean * (floor_y - scene.lean.z);
    if windy() {
        lean *= 1. + 0.5 * gust(lands + scene.origin, scene.seconds - fract(clock) * turn);
    }
    let path = vec3f(-lean.x, 1., -lean.y);
    let up = high * (1. - fract(clock));
    let at = array(vec2f(-1., 0.), vec2f(1., 0.), vec2f(1., 1.),
                   vec2f(-1., 0.), vec2f(1., 1.), vec2f(-1., 1.))[corner];
    let foot = vec3f(lands.x, floor_y, lands.y) + path * up;
    // As wide to the eye whichever way it leans.
    let side = normalize(cross(path, eye));
    let p = foot + side * (at.x * span * 0.0007)
        + normalize(path) * (at.y * min(span * 0.028, 1.6));
    let key = lighting();
    let day = key.ambient * 1.15 + key.direct * 0.25;
    return Streak(clip(scene.view, p), (day + drop_light(foot) * 0.5) * scene.exposure, at);
}

@fragment fn shade_rain(s: Streak) -> @location(0) vec4f {
    let along = smoothstep(0., 0.25, s.at.y) * (1. - s.at.y);
    return vec4f(tone_map(s.lit), 0.55 * along * scene.rain.z);
}
