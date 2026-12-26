// What every pipeline reads: the frame, the clock, the wind and the lamps.
// The constants these use come from render::shaders::prelude.

// Mirror SceneUniform. Both projections are orthographic, so their fourth
// rows carry light parameters instead of clip W.
struct Projection {
    columns: mat4x4f,
}
struct Scene {
    view: Projection,
    light: Projection,
    limb_scale: f32,
    sun_y: f32,
    origin: vec2f,
    // Presentation seconds, wrapped at MOTION_PERIOD. Never sim time.
    seconds: f32,
    // Linear scale before the tone map (environment::Light::exposure).
    exposure: f32,
    // A set bit turns off one row of render::effects::EFFECTS.
    effects_off: u32,
    // Metres from the world origin to the land's edge, or zero for none.
    land: f32,
    // Lowest ground, mist height, mist and haze extinction per metre.
    air: vec4f,
    // Light the air scatters toward the eye; clip depth of the camera target.
    scatter: vec4f,
    // How hard it rains, how wet open ground is, and how far the still sky
    // map can be trusted to say what stands over a spot.
    rain: vec4f,
    // Where the wind goes, east and south in metres a second, and the share
    // by which gusts change it. Read it through wind_at.
    wind: vec4f,
    // How the rain leans, east and south per metre of fall, and the height
    // at which `leaning` moves nothing.
    lean: vec4f,
}
@group(0) @binding(BIND_SCENE) var<uniform> scene: Scene;
// The sky pass's frame, whose light projection is the top-down view.
@group(0) @binding(BIND_SKY) var<uniform> sky: Scene;
// The highest surface over each texel of a level square around the camera
// target, the same without what moves, and that again as the leaning rain
// sees it: where each drop lands.
@group(0) @binding(BIND_SKY_MAP) var sky_map: texture_depth_2d;
@group(0) @binding(BIND_SKY_STILL) var sky_still: texture_depth_2d;
@group(0) @binding(BIND_RAIN_MAP) var rain_map: texture_depth_2d;

// Mirror render::lamps: the lights that burn in this view, and a grid over
// the sky pass's square whose cells list those that reach them, a byte each.
struct Lamp {
    at: vec3f,
    reach: f32,
    // Linear light a metre away.
    light: vec3f,
    // How brightly its own flame or pane shows.
    own: f32,
    // The side it shines to, or zero for all around.
    out: vec3f,
    // The walls of the building it is in: the first, and how many.
    first: u32,
    walls: u32,
    // Precomputed 1 / max(light) and FAINT / max(light).
    inv_strongest: f32,
    faint: f32,
}
// A wall round a room: its ends on the ground, its top, and whether it
// still stands.
struct Wall {
    ends: vec4f,
    top: f32,
    up: u32,
}
struct Lamps {
    count: u32,
    mapped: u32,
    // Where the cells lie on the ground (render::lamps::Grid).
    low: vec2f,
    side: f32,
    lights: array<Lamp, LAMP_MOST>,
    walls: array<Wall, LAMP_WALLS>,
    cells: array<array<vec4u, LAMP_CELL / 16u>, LAMP_GRID * LAMP_GRID>,
}
@group(0) @binding(BIND_LAMPS) var<storage, read> lamps: Lamps;

// The cell of the lamp grid over `p`, or LAMP_OFF_GRID.
fn lamp_cell(p: vec3f) -> u32 {
    let spot = (p.xz - lamps.low) / lamps.side;
    if any(spot < vec2f(0.)) || any(spot >= vec2f(f32(LAMP_GRID))) {
        return LAMP_OFF_GRID;
    }
    let cell = vec2u(spot);
    return cell.y * LAMP_GRID + cell.x;
}

// The `i`th light a cell lists, or LAMP_NONE past its last.
fn listed(cell: u32, i: u32) -> u32 {
    return (lamps.cells[cell][i / 16u][i / 4u % 4u] >> (8u * (i % 4u))) & 255u;
}

fn effect(flag: u32) -> bool {
    return (scene.effects_off & flag) == 0u;
}

fn clip(projection: Projection, p: vec3f) -> vec4f {
    return vec4f((projection.columns * vec4f(p, 1.)).xyz, 1.);
}

fn relative(p: vec3f) -> vec3f {
    return p - vec3f(scene.origin.x, 0., scene.origin.y);
}

fn hash(p: vec2f) -> f32 {
    var q = fract(vec3f(p.xyx) * vec3f(0.1031, 0.1030, 0.0973));
    q += dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}

fn noise(p: vec2f) -> f32 {
    let a = floor(p);
    let b = smoothstep(vec2f(0.), vec2f(1.), fract(p));
    return mix(mix(hash(a), hash(a + vec2f(1,0)), b.x),
               mix(hash(a + vec2f(0,1)), hash(a + 1.), b.x), b.y);
}

const INV_SQRT2 = 0.70710678;
const OCTANTS = array<vec2f, 8>(
    vec2f(1., 0.),
    vec2f(INV_SQRT2, INV_SQRT2),
    vec2f(0., 1.),
    vec2f(-INV_SQRT2, INV_SQRT2),
    vec2f(-1., 0.),
    vec2f(-INV_SQRT2, -INV_SQRT2),
    vec2f(0., -1.),
    vec2f(INV_SQRT2, -INV_SQRT2),
);

fn windy() -> bool {
    return effect(EFFECT_WIND) && any(scene.wind.xy != vec2f(0.));
}

// A wave of -1 to 1 running downwind over the ground, `metres` from crest to
// crest, that passes a place `turns` times in MOTION_PERIOD. It only ever
// runs along the two nearest of eight set directions, by how near each is.
// So when the wind turns or drops nothing jumps, however far out or late it
// is: neither place nor time is multiplied by the wind.
fn wave(at: vec2f, metres: f32, turns: f32, seconds: f32) -> f32 {
    const FULL = 6.2831853;
    let turn = scene.wind.w;
    let inv_metres = 1. / metres;
    // Bent crests, or the ground looks combed.
    let phase = 0.7 * noise(at * (1.1 * inv_metres) + turns) - fract(turns * seconds / MOTION_PERIOD);
    let base = i32(floor(turn));
    let w1 = turn - f32(base);
    let along0 = dot(at, OCTANTS[base & 7]) * inv_metres;
    let along1 = dot(at, OCTANTS[(base + 1) & 7]) * inv_metres;
    return (1. - w1) * sin(FULL * (fract(along0) + phase))
        + w1 * sin(FULL * (fract(along1) + phase));
}

// What a gust makes of the wind at a place in the world, as a share of it.
fn gust(at: vec2f, seconds: f32) -> f32 {
    if scene.wind.z == 0. {
        return 0.;
    }
    return scene.wind.z * (0.6 * wave(at, 34., 230., seconds) + 0.4 * wave(at, 13., 560., seconds));
}

// The one wind that all that moves in it reads: east and south, in metres a
// second. Ask only where it is `windy`.
fn wind_at(at: vec2f) -> vec2f {
    return scene.wind.xy * (1. + gust(at, scene.seconds));
}

// Where a point lies on the rain map: all that one drop would pass on its way
// down is at one place there, at its own height.
fn leaning(p: vec3f) -> vec3f {
    let q = p.xz + scene.lean.xy * (p.y - scene.lean.z);
    return vec3f(q.x, p.y, q.y);
}

struct Light {
    direction: vec3f,
    direct: vec3f,
    ambient: vec3f,
}

fn lighting() -> Light {
    let v = scene.view.columns;
    let l = scene.light.columns;
    return Light(vec3f(v[3].w, scene.sun_y, l[3].w),
                 vec3f(l[0].w, l[1].w, l[2].w),
                 vec3f(v[0].w, v[1].w, v[2].w));
}

// Leave the painted palette alone until the brightest channel approaches
// clipping. Scale all three together so highlights keep their hue.
fn tone_map(rgb: vec3f) -> vec3f {
    let peak = max(rgb.r, max(rgb.g, rgb.b));
    const KNEE = 0.85;
    if peak <= KNEE {
        return rgb;
    }
    let excess = peak - KNEE;
    let mapped = KNEE + excess / (1. + excess / (1. - KNEE));
    return rgb * (mapped / peak);
}
