// Streaks of rain, over common.wgsl (see render::shaders::rain).

struct Streak {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) lit: vec3f,
    // Across the streak from -1 to 1, and up it from 0 to 1.
    @location(1) at: vec2f,
}

// What the lamps in the open add to a drop.
fn drop_light(p: vec3f) -> vec3f {
    var sum = vec3f(0.);
    if !effect(EFFECT_LAMPS) {
        return sum;
    }
    let cell = lamp_cell(p);
    if cell == LAMP_OFF_GRID {
        return sum;
    }
    for (var i = 0u; i < LAMP_CELL; i++) {
        let index = listed(cell, i);
        if index == LAMP_NONE {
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
    // A drop crosses the air in a time that divides MOTION_PERIOD, as the
    // square's side is a power of two.
    let rows = transpose(scene.view.columns);
    let across = rows[0].xyz;
    let span = 2. / length(across);
    // Mirror render::rain::square.
    let square = exp2(ceil(log2(max(span * 2., RAIN_MIN_SQUARE)) - 1e-4));
    let high = square * 0.25;
    let turn = high / RAIN_FALL;
    let clock = scene.seconds / turn + hash(vec2f(f32(drop) * 0.731, 3.7));
    let fall = floor(clock) % (MOTION_PERIOD / turn);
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
    let sky_c = sky.light.columns;
    let uv = vec2f(sky_c[0].x * ground.x + sky_c[3].x, sky_c[2].y * ground.y + sky_c[3].y)
        * vec2f(0.5, -0.5) + 0.5;
    var floor_y = target_point.y;
    if all(uv >= vec2f(0.)) && all(uv < vec2f(1.)) {
        let size = vec2f(textureDimensions(rain_map));
        floor_y = (sky_c[3].z - textureLoad(rain_map, vec2i(uv * size), 0)) / -sky_c[1].z;
    }
    // It comes down the wind it met on its way in, stronger in a gust.
    var lean = scene.lean.xy;
    let lands = ground - lean * (floor_y - scene.lean.z);
    let up = high * (1. - fract(clock));
    let streak_len = min(span * 0.028, 1.6);
    let clip_scale = vec2f(length(across), length(rows[1].xyz));
    let foot_margin = (streak_len + span * 0.001) * clip_scale;
    // Conservative frustum reject before gust() and drop_light().
    let base_foot = vec3f(lands.x - lean.x * up, floor_y + up, lands.y - lean.y * up);
    let base_clip = clip(scene.view, base_foot);
    let gust_margin = foot_margin
        + (0.5 * abs(scene.wind.z) * length(lean) * up) * clip_scale;
    if abs(base_clip.x) > 1. + gust_margin.x || abs(base_clip.y) > 1. + gust_margin.y {
        return Streak(vec4f(2., 2., 2., 1.), vec3f(0.), vec2f(0.));
    }
    if windy() {
        lean *= 1. + 0.5 * gust(lands + scene.origin, scene.seconds - fract(clock) * turn);
    }
    let path = vec3f(-lean.x, 1., -lean.y);
    let foot = vec3f(lands.x, floor_y, lands.y) + path * up;
    let foot_clip = clip(scene.view, foot);
    if abs(foot_clip.x) > 1. + foot_margin.x || abs(foot_clip.y) > 1. + foot_margin.y {
        return Streak(vec4f(2., 2., 2., 1.), vec3f(0.), vec2f(0.));
    }
    let at = array(vec2f(-1., 0.), vec2f(1., 0.), vec2f(1., 1.), vec2f(-1., 1.))[corner];
    // As wide to the eye whichever way it leans.
    let side = normalize(cross(path, eye));
    let p = foot + side * (at.x * span * 0.0007)
        + normalize(path) * (at.y * streak_len);
    let key = lighting();
    let day = key.ambient * 1.15 + key.direct * 0.25;
    return Streak(clip(scene.view, p), (day + drop_light(foot) * 0.5) * scene.exposure, at);
}

@fragment fn shade_rain(s: Streak) -> @location(0) vec4f {
    let along = smoothstep(0., 0.25, s.at.y) * (1. - s.at.y);
    return vec4f(tone_map(s.lit), 0.55 * along * scene.rain.z);
}
