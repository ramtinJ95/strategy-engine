// Every surface the engine draws, lit by one rule: the vertex stream of
// pages, and `lit_surface`, which the solid and the water passes both shade
// with. The constants these use come from render::shaders::prelude.

@group(0) @binding(BIND_SHADOW_MAP) var shadow_map: texture_depth_2d;
@group(0) @binding(BIND_SHADOW_SAMPLER) var shadow_sampler: sampler_comparison;
@group(0) @binding(BIND_ATLAS) var atlas: texture_2d_array<f32>;
@group(0) @binding(BIND_BRUSH) var brush: sampler;

struct Vertex {
    @location(0) world: vec3f,
    @location(1) paint: vec4f,
}

struct Surface {
    @builtin(position) clip: vec4f,
    @location(0) relative: vec3f,
    @location(1) @interpolate(linear, centroid) pigment: vec3f,
    @location(2) quad: vec2f,
    @location(3) @interpolate(flat) finish_flags: u32,
    // The solved surface current in m/s (east, south), interpolated
    // across each water face. Zero for every other finish.
    @location(4) current: vec2f,
}

// Water paint carries the current in red and green around 128 and the
// vertex's depth shade in blue (see finish::water).
fn current(paint: vec4f, finish: u32) -> vec2f {
    if finish != WATER {
        return vec2f(0.);
    }
    return (round(paint.rg * 255.) - 128.) * CURRENT_STEP;
}

@vertex fn project(v: Vertex, @builtin(vertex_index) index: u32,
                   @builtin(instance_index) first_moving: u32) -> Surface {
    let p = relative(v.world);
    // Keep the moving bit above the flat finish byte. At an MSAA edge
    // the pixel centre can be outside the quad, so its UV isn't a flag.
    var flags = u32(round(v.paint.a * 255.));
    var quad = vec2f(0.);
    if index >= first_moving {
        flags |= MOVING_FLAG;
        let corner = (index - first_moving) % 4u;
        quad = array(vec2f(0,0), vec2f(1,0), vec2f(1,1), vec2f(0,1))[corner];
    }
    return Surface(clip(scene.view, p), p, v.paint.rgb, quad, flags, current(v.paint, flags));
}

// Noise at `cells` lattice cells per metre, faded to its mean before a
// pixel spans a whole cell. Finer than that it can only flicker as the
// view pans or zooms.
fn grain(q: vec2f, cells: f32, footprint: f32) -> f32 {
    let fade = smoothstep(0.5, 1., footprint * cells);
    if fade >= 1. {
        return 0.5;
    }
    return mix(noise(q), 0.5, fade);
}

struct Mapping {
    texels: vec2f,
    u: vec3f,
    v: vec3f,
}

fn mapping(p: vec3f, normal: vec3f, material: u32) -> Mapping {
    let up = vec3f(0,1,0);
    // Axis-aligned walls keep level courses. Never dot a noisy measured
    // tangent against a distant world position. Foliage always unfolds,
    // even on steep crown facets.
    if material != FOLIAGE && max(abs(normal.x), abs(normal.z)) > 0.999999 {
        let u = select(vec3f(sign(normal.z),0,0), vec3f(0,0,-sign(normal.x)),
                       abs(normal.x) > abs(normal.z));
        return Mapping(vec2f(dot(p, u), p.y) * 16., u, up);
    }

    // Unfold the plane onto XZ without foreshortening. For an in-plane
    // step d, dot(n,d) = 0, so d.xz - k*d.y equals its projection onto
    // the orthonormal pair u,v. Only height multiplies the measured slope.
    let n = select(-normal, normal, normal.y > -0.5);
    let k = n.xz / (1. + n.y);
    let u = vec3f(1,0,0) - k.x * (n + up);
    let v = vec3f(0,0,1) - k.y * (n + up);
    let t = (p.xz - k * p.y) * 16.;
    // On either ridge axis, V points uphill.
    if material == TILE && n.y < 0.99999 {
        if abs(n.x) > abs(n.z) {
            let dir = select(1., -1., n.x > 0.);
            return Mapping(vec2f(t.y, t.x * dir), v, u * dir);
        }
        let dir = select(1., -1., n.z > 0.);
        return Mapping(vec2f(t.x, t.y * dir), u, v * dir);
    }
    return Mapping(t, u, v);
}

struct Stroke {
    tint: vec4f,
    relief: vec4f,
}

// Hold the middle of a magnified brush mark, with at least a pixel of
// transition. Return to trilinear before minification.
fn stroke(texels: vec2f, layer: i32, footprint: f32) -> Stroke {
    let span = footprint * 16.;
    let width = clamp(span, 0.3, 1.);
    let margin = vec2f(0.5 * width);
    let f = fract(texels);
    let edge = (f - clamp(f, margin, 1. - margin)) / width;
    let st = (floor(texels) + 0.5 + edge) / ATLAS_SIDE;
    let lod = log2(max(1., span));
    return Stroke(textureSampleLevel(atlas, brush, st, layer, lod),
                  textureSampleLevel(atlas, brush, st, layer + 1, lod));
}

struct Water {
    rgb: vec3f,
    normal: vec3f,
}

// Streaks along the current: average world-anchored noise along the
// flow direction (a short line integral), never a rotated frame.
fn streaks(q: vec2f, along: vec2f) -> f32 {
    var sum = 0.;
    for (var k = -2; k <= 2; k++) {
        sum += noise((q + along * (0.45 * f32(k))) * 1.7);
    }
    return sum * 0.2;
}

// The depth swatch the surface is drawn over; with the water surface
// effect off, it is all that remains. Swatches are sRGB, like vertex paint.
fn still_water(shade: f32) -> vec3f {
    return mix(vec3f(0.34, 0.59, 0.54), vec3f(0.12, 0.42, 0.48), shade);
}

// Two layers carry the painted water finish and the streaks downstream at
// the solved surface velocity, each restarting half a cycle apart and
// faded out at its restart. Everything that moves samples continuous
// horizontal coordinates, so neighbouring faces agree along their shared
// edges; each face's own frame only orients the relief for lighting.
// Where the solver says still, nothing depends on the clock.
fn water(p: vec3f, current: vec2f, shade: f32, footprint: f32, n: vec3f) -> Water {
    // Swatches are sRGB, like vertex paint.
    const WATER_CREST = vec3f(0.86, 0.83, 0.72);
    const WATER_SHEEN = vec3f(0.66, 0.71, 0.69);
    const CREST_STRENGTH = 0.62;
    const SHEEN_STRENGTH = 0.16;
    // Below CALM (m/s) the surface stays glassy; streaks are fully formed by RACING.
    const CALM = 0.08;
    const RACING = 1.4;
    // Seconds per advection cycle. Divides render::MOTION_PERIOD.
    const FLOW_CYCLE = 2.;
    // Below STILL (m/s) the layers ease to an even, unchanging blend.
    const STILL = 0.02;
    let world = p.xz + scene.origin;
    let speed = length(current);
    let agitation = smoothstep(CALM, RACING, speed);
    let along = select(vec2f(0.), current / speed, speed > 1e-4);
    let phase = fract(scene.seconds / FLOW_CYCLE + vec2f(0., 0.5));
    let weight = mix(0.5, 1. - abs(1. - 2. * phase.x), smoothstep(0., STILL, speed));
    let m = mapping(p, n, WATER);
    let near = 1. - smoothstep(0.2, 0.7, footprint);
    let need_streaks = agitation * near > 0.;
    var tint = vec4f(0.);
    var relief = vec4f(0.);
    var streak = 0.;
    for (var i = 0; i < 2; i++) {
        let travel = current * (phase[i] * FLOW_CYCLE);
        let shift = vec2f(0.37, 0.61) * f32(i);
        let mark = stroke((p.xz + shift - travel) * 16., i32(WATER) * 2, footprint);
        let w = select(1. - weight, weight, i == 0);
        tint += mark.tint * w;
        relief += mark.relief * w;
        if need_streaks {
            streak += streaks(world + shift * 7. - travel, along) * w;
        }
    }
    var rgb = still_water(shade);
    rgb *= mix(vec3f(1.), tint.rgb * (255. / 128.), 0.3 + 0.7 * agitation);
    var crest = 0.;
    if need_streaks {
        // Streak contrast collapses with the blend; restore its spread.
        streak = 0.5 + (streak - 0.5) * (1. + 0.6 * (1. - abs(2. * weight - 1.)));
        crest = smoothstep(0.55, 0.8, streak) * agitation * near;
    }
    rgb = mix(rgb, WATER_CREST, crest * CREST_STRENGTH + agitation * (1. - near) * 0.12);
    rgb = mix(rgb, WATER_SHEEN, (1. - agitation) * SHEEN_STRENGTH);
    let bump = (relief.rgb * 255. - 128.) * vec3f(vec2f(0.25 + 0.75 * agitation), 1.);
    var normal = normalize(m.u * bump.x + m.v * bump.y + n * bump.z);
    if windy() {
        // The wind raises its own waves, whatever the current does under
        // them, and a gust darkens the water as it crosses it.
        let g = gust(world, scene.seconds);
        let blow = scene.wind.xy * ((1. + g) / WIND_FULL);
        let force = length(blow);
        let mid = 1. - smoothstep(0.4, 1.2, footprint);
        let fine = 1. - smoothstep(0.12, 0.45, footprint);
        var swell = 0.;
        if mid > 0. {
            swell += wave(world, 2.7, 700., scene.seconds) * mid;
        }
        if fine > 0. {
            swell += 0.6 * wave(world, 1.1, 1240., scene.seconds) * fine;
        }
        rgb *= 1. + 0.14 * force * swell - 0.12 * force * g;
        if fine > 0. {
            rgb = mix(rgb, WATER_CREST, 0.35 * fine * force * smoothstep(0.9, 1.5, swell));
        }
        if swell != 0. {
            normal = normalize(normal + vec3f(blow.x, 0., blow.y) * (0.22 * swell));
        }
    }
    return Water(min(rgb, vec3f(1.)), normal);
}

// A small contact-hardening filter in light space. Work in metres: the fitted
// orthographic map changes scale and aspect with the clock and camera.
fn shadow_visibility(uv: vec2f, z: f32, n: vec3f, sun_dir: vec3f) -> f32 {
    let c = scene.light.columns;
    let row0 = vec3f(c[0].x, c[1].x, c[2].x);
    let row1 = vec3f(c[0].y, c[1].y, c[2].y);
    let row2 = vec3f(c[0].z, c[1].z, c[2].z);
    let scale = vec2f(length(row0), length(row1));
    let uv_per_m = 0.5 * scale;
    let depth_per_m = length(row2);
    let size = vec2f(textureDimensions(shadow_map));
    // A shadow texel at a crease can belong to the neighbouring slope,
    // where the rasterizer's slope bias no longer covers this receiver.
    let depth = z - min(1. / (uv_per_m.x * size.x), 0.015) * depth_per_m;
    let centre = textureSampleCompareLevel(shadow_map, shadow_sampler, uv, depth);
    let facing = dot(n, sun_dir);
    if facing < 0.1 {
        return centre;
    }

    // Follow the receiver plane through each tap rather than widening the
    // caster bias (which would separate feet and eaves from their shadows).
    let slope = vec2f(dot(n, row0), -dot(n, row1)) / (scale * facing);
    // At grazing incidence even a small kernel spans a long strip of wall.
    let reach = min(vec2f(0.13), 2.5 / (size * uv_per_m)) * smoothstep(0.1, 0.35, facing);
    let taps = array(vec2f(1,0), vec2f(0,1), vec2f(-1,0), vec2f(0,-1),
                     vec2f(0.53,0.53), vec2f(-0.53,0.53), vec2f(-0.53,-0.53), vec2f(0.53,-0.53));
    let inv_depth_per_m = 1. / depth_per_m;
    let reach_uv = reach * uv_per_m;
    let slope_reach = slope * reach;
    let max_pixel = size - 1.;
    var gap = 0.;
    for (var i = 0u; i < 4u; i++) {
        let tap = taps[i];
        let pixel = clamp((uv + tap * reach_uv) * size, vec2f(0.), max_pixel);
        let blocker = textureLoad(shadow_map, vec2i(pixel), 0);
        gap = max(gap, (depth - blocker) * inv_depth_per_m + dot(slope_reach, tap));
    }
    // Keep the original bilinear comparison at contact. Distant roofs and
    // crowns cast a broader penumbra; no per-frame jitter or history.
    if gap <= 0.15 {
        return centre;
    }
    let radius = reach * smoothstep(0.15, 3.5, gap);
    let radius_uv = radius * uv_per_m;
    let slope_d = slope * (radius * depth_per_m);
    var sum = 2. * centre;
    for (var i = 0u; i < 8u; i++) {
        let tap = taps[i];
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler,
            uv + tap * radius_uv, depth + dot(slope_d, tap));
    }
    return sum * 0.1;
}

// Pre-unpacked orthographic top-down sky map transform (Camera::sky is pure
// diagonal scale + translate). Shared across sky_visibility, wetting and lamplight.
struct SkyInfo {
    size: vec2f,
    clip_scale: vec2f,
    clip_bias: vec2f,
    uv_scale: vec2f,
    uv_bias: vec2f,
    px_scale: vec2f,
    px_bias: vec2f,
    z_scale: f32,
    z_bias: f32,
    range: f32,
    top: f32,
}

fn sky_info() -> SkyInfo {
    let c = sky.light.columns;
    let size = vec2f(textureDimensions(sky_map));
    let clip_scale = vec2f(c[0].x, c[2].y);
    let clip_bias = vec2f(c[3].x, c[3].y);
    let uv_scale = clip_scale * vec2f(0.5, -0.5);
    let uv_bias = clip_bias * vec2f(0.5, -0.5) + 0.5;
    let z_scale = c[1].z;
    let z_bias = c[3].z;
    let range = -1. / z_scale;
    let top = z_bias * range;
    return SkyInfo(
        size,
        clip_scale,
        clip_bias,
        uv_scale,
        uv_bias,
        uv_scale * size,
        uv_bias * size,
        z_scale,
        z_bias,
        range,
        top,
    );
}

// The share of a face's cosine-weighted sky that no nearby surface hides,
// read from the sky pass for every surface the engine draws. In each of
// eight directions the horizon is the steepest rise to the highest surface
// half a metre or a metre and a half away; a horizon at elevation e hides
// sin²(e) of a level face's sky that way. Directions weigh by how much the
// face looks along them, so a wall ignores the building behind it. The map
// is a height field: it cannot see under an eave or through a crown, so it
// never hides more than half the sky, and a room seen through a cutaway
// stays legible under its roof. Beyond the mapped square
// the sky is open, faded over its outer rim, and the term fades out where a
// texel grows too coarse to resolve a pace. Only the sky dims; light the
// ground bounces up arrives from below.
fn sky_visibility(p: vec3f, n: vec3f, info: SkyInfo) -> f32 {
    // Sky visibility. Off, the sky pass isn't encoded and its map is stale.
    if !effect(EFFECT_SKY) {
        return 1.;
    }
    let texel = 2. / (info.clip_scale.x * info.size.x);
    let rim = p.xz * info.clip_scale + info.clip_bias;
    let strength = (1. - smoothstep(0.25, SKY_FADED_TEXEL, texel))
        * (1. - smoothstep(0.85, 0.97, max(abs(rim.x), abs(rim.y))));
    if strength <= 0. {
        return 1.;
    }
    let q_px = (p.xz + n.xz * 0.15) * info.px_scale + info.px_bias;
    let base_y = info.top - p.y;
    var hidden = 0.;
    var total = 0.;
    for (var k = 0u; k < 8u; k++) {
        let u = OCTANTS[k];
        let w = max(0., 1. + 2. * dot(u, n.xz));
        if w <= 0. {
            continue;
        }
        let step_px = u * info.px_scale;
        var t = 0.;
        let px0 = q_px + step_px * 0.5;
        if all(px0 >= vec2f(0.)) && all(px0 < info.size) {
            let rise0 = base_y - textureLoad(sky_map, vec2i(px0), 0) * info.range;
            t = max(t, rise0 * 2.);
        }
        let px1 = q_px + step_px * 1.5;
        if all(px1 >= vec2f(0.)) && all(px1 < info.size) {
            let rise1 = base_y - textureLoad(sky_map, vec2i(px1), 0) * info.range;
            t = max(t, rise1 * (2. / 3.));
        }
        if t > 0. {
            let t2 = t * t;
            hidden += w * (t2 / (t2 + 1.));
        }
        total += w;
    }
    return 1. - 0.5 * strength * hidden / total;
}

// Light reflected up from the ground, for every surface the engine draws.
// The open ground under the sky is a warm earth that takes the sun by its
// elevation and the sky in full; a face receives the share of it that lies
// below its horizon. Shaded ground is not modelled yet.
fn ground_bounce(key: Light, normal: vec3f, sun_dir: vec3f) -> vec3f {
    // Linear albedo of sunlit earth, dirt and dry grass.
    const GROUND = vec3f(0.21, 0.17, 0.11);
    let ground = GROUND * (key.ambient + key.direct * max(0., sun_dir.y));
    return ground * (0.5 - 0.5 * normal.y);
}

// Air between a surface and the orthographic eye, far above and behind
// the view. Mist thins exponentially with height above the lowest ground,
// so its optical depth along the slanted ray is closed-form; haze grows
// with view depth behind the camera target. Past the land's edge there is
// nothing to see, so the air closes over the ground that fills the view.
// Every surface, water included, fades toward the same scattered light.
fn through_air(p: vec3f, clip_z: f32, depth_per_m: f32, rise: f32, lit: vec3f) -> vec3f {
    let air = scene.air;
    let above = max(0., p.y - air.x);
    let mist = air.z * air.y / rise * exp(-above / max(air.y, 1e-3));
    let behind = max(0., (clip_z - scene.scatter.w) / depth_per_m);
    var clear = exp(-(mist + air.w * behind));
    if scene.land > 0. {
        let at = abs(p.xz + scene.origin);
        // Rounded, so the haze gathers around the land and not in a square.
        let past = length(max(at - scene.land + 40., vec2f(0.))) - 40.;
        clear *= 1. - 0.78 * smoothstep(-6., 80., past);
    }
    return mix(scene.scatter.rgb, lit, clear);
}

// The share of a lamp's light that reaches `p`, by the sky pass's heights
// along the way. The map sees roofs, not what is under them, so the last
// metre or so under an eave at either end hides nothing. Beyond that a ray
// is the darker the deeper it runs inside what covers it, which gives every
// shadow a soft edge: a wide one far behind what casts it.
fn lamp_shadow(p: vec3f, at: vec3f, from_px: vec2f, start_open: bool, info: SkyInfo) -> f32 {
    const EAVE = 1.1;
    // How wide the light itself is, for the soft edges.
    const SIZE = 1.;
    // Metres between samples: about as wide as a barrel.
    const STEP = 0.5;
    let way = at - p;
    let run = length(way.xz);
    if lamps.mapped == 0u || run < 0.3 {
        return 1.;
    }
    // The map is orthographic, so equal steps on the ground are equal there.
    // A lamp off the map shines unshadowed.
    let at_px = at.xz * info.px_scale + info.px_bias;
    if any(at_px < vec2f(0.)) || any(at_px >= info.size) {
        return 1.;
    }
    // One metre across the ray, in texels on the map.
    let across_px = vec2f(-way.z, -way.x) * (0.5 * info.clip_scale.x / run) * info.size;
    let inv_range = -info.z_scale;
    let solid_span = 0.22 * inv_range;
    // Whether the sky is open above the start of the run being crossed.
    var open = start_open;
    var dark = 0.;
    // The run of cover being crossed: how dark it is if the sky opens again
    // before the lamp, and if the lamp hangs under it.
    var between = 0.;
    var over_lamp = 0.;
    // Samples sit at set distances from the lamp, so what a ray hits depends
    // on its direction alone and a narrow thing's shadow keeps a clean edge.
    let step_part = STEP / run;
    for (var i = min(floor(run / STEP + 0.5), 32.); i > 0.; i -= 1.) {
        let part = 1. - (i - 0.5) * step_part;
        let uv_px = mix(from_px, at_px, part);
        let y = p.y + way.y * part;
        let limit = info.z_bias + (y + 0.08) * info.z_scale;
        var texel = 0.;
        if limit > 0. {
            texel = textureLoad(sky_map, vec2i(uv_px), 0);
        }
        if limit <= 0. || texel >= limit {
            dark = max(dark, between);
            if dark > 0.98 {
                return 0.;
            }
            open = true;
            between = 0.;
            over_lamp = 0.;
            continue;
        }
        // Under the cover `p` itself stands under, the first metre is free.
        if !open && part * run <= EAVE {
            continue;
        }
        let solid = smoothstep(0., solid_span, limit - texel);
        let first = select(1., smoothstep(EAVE, EAVE + 0.6, part * run), !open);
        let end_fade = smoothstep(EAVE, EAVE + 0.6, (1. - part) * run) * first;
        let cur_between = max(dark, between);
        let cur_over = max(dark, over_lamp);
        let here_max = select(solid * min(1., EAVE / (SIZE * part)), solid * first, !open);
        let last_max = solid * end_fade;
        if here_max <= cur_between && last_max <= cur_over {
            continue;
        }
        // How far the ray is from open sky on its nearer side.
        var deep = EAVE;
        for (var s = -1.; s < 2.; s += 2.) {
            let side_px = across_px * s;
            var near = 0.;
            var far = deep;
            if textureLoad(sky_map, vec2i(uv_px + side_px * far), 0) < limit {
                continue;
            }
            for (var k = 0; k < 4; k++) {
                let mid = (near + far) * 0.5;
                if textureLoad(sky_map, vec2i(uv_px + side_px * mid), 0) < limit {
                    near = mid;
                } else {
                    far = mid;
                }
            }
            deep = far;
            if s < 0. {
                let under_now = solid * smoothstep(0.5, 1., deep / EAVE);
                let here_now = select(
                    solid * min(1., deep / (SIZE * part)),
                    under_now * first,
                    !open,
                );
                let last_now = under_now * end_fade;
                if here_now <= cur_between && last_now <= cur_over {
                    break;
                }
            }
        }
        let under = solid * smoothstep(0.5, 1., deep / EAVE);
        let here = select(solid * min(1., deep / (SIZE * part)), under * first, !open);
        let last = under * end_fade;
        // Dark whether the sky opens again before the lamp or not.
        if last > 0.98 {
            return 0.;
        }
        between = max(between, here);
        over_lamp = max(over_lamp, last);
    }
    return 1. - max(dark, over_lamp);
}

struct Way {
    // Whether the light gets there at all, and without leaving the room.
    open: bool,
    within: bool,
}

// How the light of a lamp inside a building gets to `p`: not at all where a
// wall that stands is in the way, at any angle; straight, in the same room;
// or out over the walls or where one is gone, past whatever else there is.
fn way_out(p: vec3f, lamp: Lamp) -> Way {
    let way = p - lamp.at;
    var within = true;
    for (var i = lamp.first; i < lamp.first + lamp.walls; i++) {
        let wall = lamps.walls[i];
        if p.y > wall.top {
            within = false;
        }
        let a = wall.ends.xy - lamp.at.xz;
        let e = wall.ends.zw - wall.ends.xy;
        let turn = way.x * e.y - way.z * e.x;
        if turn == 0. {
            continue;
        }
        // Where the two cross, as shares of the ray and of the wall.
        let ray = (a.x * e.y - a.y * e.x) / turn;
        let along = (a.x * way.z - a.y * way.x) / turn;
        if ray > 0. && ray < 1. && along > -0.001 && along < 1.001 {
            if wall.up != 0u && lamp.at.y + way.y * ray < wall.top {
                return Way(false, false);
            }
            within = false;
        }
    }
    return Way(true, within);
}

// The share of the rain that lands on a face at `p`: none where anything
// still stands over it, with an edge as soft as a drip line. Taps follow the
// face, so a pitched roof never shelters itself, and stand clear of a wall.
fn rained_on(p: vec3f, n: vec3f, info: SkyInfo) -> f32 {
    if scene.rain.z <= 0. {
        return 1.;
    }
    // How much higher than the face a surface is before it shelters it.
    const CLEAR = 0.15;
    const EDGE = 0.22;
    let slope = -n.xz / max(n.y, 0.5);
    let q = p.xz + n.xz * 0.2;
    let y0 = p.y + CLEAR;
    let base_uv = (q + scene.lean.xy * (y0 - scene.lean.z)) * info.uv_scale + info.uv_bias;
    let base_cz = info.z_scale * y0 + info.z_bias;
    let taps = array(vec2f(0.), vec2f(EDGE, 0.), vec2f(-EDGE, 0.), vec2f(0., EDGE), vec2f(0., -EDGE));
    var open = 0.;
    for (var i = 0u; i < 5u; i++) {
        let off = taps[i];
        let dy = dot(slope, off);
        let uv = base_uv + (off + scene.lean.xy * dy) * info.uv_scale;
        if any(uv < vec2f(0.)) || any(uv > vec2f(1.)) {
            return 1.;
        }
        open += textureSampleCompareLevel(rain_map, shadow_sampler, uv, base_cz + info.z_scale * dy);
    }
    return mix(1., open * 0.2, scene.rain.z);
}

// How the ground lies at `p`, from the heights a pace away on each side: how
// low it is among them in metres, then its slope. Heights run on across the
// edges of the terrain's faces, where a face's own normal jumps.
fn lie(p: vec3f, info: SkyInfo) -> vec2f {
    const PACE = 1.2;
    if scene.rain.z <= 0. {
        return vec2f(0.);
    }
    let p_px = p.xz * info.px_scale + info.px_bias;
    let dx = PACE * info.px_scale.x;
    let dz = PACE * info.px_scale.y;
    let steps = array(vec2f(dx, 0.), vec2f(-dx, 0.), vec2f(0., dz), vec2f(0., -dz));
    let base_y = info.top - p.y;
    var rise = vec4f(0.);
    for (var i = 0u; i < 4u; i++) {
        let px = p_px + steps[i];
        if any(px < vec2f(0.)) || any(px >= info.size) {
            return vec2f(0.);
        }
        // A wall beside it is no slope.
        rise[i] = clamp(base_y - textureLoad(sky_still, vec2i(px), 0) * info.range, -0.3, 0.3);
    }
    let low = dot(clamp(rise, vec4f(-0.1), vec4f(0.1)), vec4f(0.25));
    return vec2f(low, length(rise.xz - rise.yw) / (2. * PACE));
}

// Rings where drops land on standing water, each spreading for a second.
fn rain_rings(at: vec2f, footprint: f32) -> f32 {
    const CELL = 0.7;
    let near = 1. - smoothstep(0.05, 0.14, footprint);
    if scene.rain.x <= 0. || near <= 0. {
        return 0.;
    }
    let cell = floor(at / CELL);
    let clock = scene.seconds + hash(cell * 0.37);
    // Whole seconds, wrapped with the clock (render::MOTION_PERIOD).
    let drop = cell + (floor(clock) % MOTION_PERIOD) * vec2f(0.173, 0.291);
    if hash(drop + 5.1) > scene.rain.x {
        return 0.;
    }
    let age = fract(clock);
    let middle = (cell + 0.36 + 0.28 * vec2f(hash(drop), hash(drop.yx + 9.4))) * CELL;
    let off = abs(distance(at, middle) - 0.03 - age * 0.2);
    let width = max(0.018, footprint * 0.7);
    return near * (1. - age) * (1. - smoothstep(0., width, off));
}

// What rain leaves on a surface.
struct Wetting {
    // Water in the pores: the colour to this power, times `dark`. It deepens
    // a colour as it darkens it.
    soak: f32,
    dark: f32,
    // The share of the sky it mirrors seen from straight on, and of a light
    // where it mirrors it best; how tight that is, how much of that holds
    // towards the eye, and off which plane.
    sky: f32,
    shine: f32,
    power: f32,
    draw: f32,
    normal: vec3f,
    // How much of it is standing water, and the rings on that.
    pool: f32,
    rings: f32,
}

// `bare` is how much of the surface is stone, tile, trodden earth or something
// without a finish, which soak up the most.
fn wetting(p: vec3f, n: vec3f, normal: vec3f, material: u32, bare: f32, footprint: f32, info: SkyInfo) -> Wetting {
    var w = Wetting(1., 1., 0., 0., 200., 0.07, normal, 0., 0.);
    // Rain and wet ground.
    if !effect(EFFECT_RAIN) || (scene.rain.y <= 0. && scene.rain.x <= 0.) {
        return w;
    }
    let world = p.xz + scene.origin;
    if IS_WATER {
        let rings = rain_rings(world, footprint);
        if rings > 0. {
            w.rings = rings * rained_on(p, n, info);
        }
        return w;
    }
    if scene.rain.y <= 0. {
        return w;
    }
    let open = rained_on(p, n, info);
    if open <= 0. {
        return w;
    }
    // Rain runs down a wall and stays on what lies flat.
    let damp = open * smoothstep(0., 0.4, scene.rain.y) * mix(0.35, 1., smoothstep(0., 0.6, n.y));
    // Land is one thing however it is painted: it soaks, and is too rough to
    // mirror anything. What is built is smoother, and leaves shed the rain.
    let land = material == GRASS || material == SCREE;
    let leaf = material == FOLIAGE;
    w.soak = 1. + damp * mix(select(0.2, 0.08, leaf), 0.35, bare);
    w.dark = 1. - damp * mix(select(0.1, 0.05, leaf), 0.2, bare);
    if !land && !leaf {
        w.sky = damp * 0.006;
        // A film only stands on what lies near flat, and earth lies rougher
        // under it than what is laid or cut.
        let film = damp * smoothstep(0.75, 0.95, n.y);
        w.shine = film * mix(0.2, select(0.45, 0.2, material == DIRT), bare);
        // The film evens out the relief under it.
        w.normal = normalize(mix(normal, n, 0.6 * damp));
    }
    // Puddles are too small to tell from far off.
    let near = 1. - smoothstep(0.15, 0.4, footprint);
    if n.y > 0.9 && near > 0. && (land || material == DIRT || material == STONE) {
        // They stand where flat ground is no higher than what is round it.
        // The ruts and hoofprints finer than the terrain's own relief are
        // grain, and the last of the water lies in the deepest.
        let ground = lie(p, info);
        let dips = 0.65 * noise(world * 0.55) + 0.35 * noise(world * 1.7);
        // Laid stones differ by less than their joints, so water runs over them.
        let hollow = select(clamp(ground.x * 6., -0.4, 0.15), 0., material == STONE);
        let low = dips + hollow - select(0., 0.27, land)
            - 0.6 * smoothstep(0.08, 0.2, ground.y);
        let level = mix(0.95, 0.6, smoothstep(0.35, 1., scene.rain.y));
        w.pool = open * near * smoothstep(0., 0.2, scene.rain.y) * smoothstep(level, level + 0.1, low);
        if w.pool > 0. {
            w.dark *= 1. - 0.55 * w.pool;
            w.sky = mix(w.sky, 0.12, w.pool);
            w.shine = mix(w.shine, 1.2, w.pool);
            w.power = mix(w.power, 300., w.pool);
            w.draw = mix(w.draw, 0.3, w.pool);
            w.normal = normalize(mix(w.normal, vec3f(0., 1., 0.), w.pool));
            w.rings = w.pool * rain_rings(world, footprint);
        }
    }
    return w;
}

// The share of a light from `way` that a wet surface mirrors to the eye. A
// film over a rough face mirrors it off many small slopes, which draws the
// image out into a streak towards whoever looks.
fn glint(w: Wetting, way: vec3f, eye: vec3f) -> f32 {
    let half_way = normalize(way + eye);
    let facing = dot(half_way, w.normal);
    if facing <= 0. {
        return 0.;
    }
    let off = half_way - w.normal * facing;
    let flat_eye = eye - w.normal * dot(eye, w.normal);
    let along = dot(off, flat_eye) * inverseSqrt(max(dot(flat_eye, flat_eye), 1e-4));
    let miss = dot(off, off) - (1. - w.draw) * along * along;
    return w.shine * exp(-0.5 * w.power * miss);
}

struct Lamplight {
    // What falls on the surface, what a glowing one shows, and what the
    // mist between it and the eye scatters.
    lit: vec3f,
    own: vec3f,
    halo: vec3f,
    // What a wet surface mirrors.
    glint: vec3f,
}

// Every lamp that reaches `p`, whose face looks along `n` and whose painted
// relief is lit along `normal`.
fn lamplight(p: vec3f, n: vec3f, normal: vec3f, glows: bool, wet: Wetting, eye: vec3f, info: SkyInfo) -> Lamplight {
    var sum = Lamplight(vec3f(0.), vec3f(0.), vec3f(0.), vec3f(0.));
    // Off, or with none burning, the list is stale.
    if !effect(EFFECT_LAMPS) {
        return sum;
    }
    let cell = lamp_cell(p);
    if cell == LAMP_OFF_GRID {
        return sum;
    }
    let chunk0 = lamps.cells[cell][0];
    if (chunk0.x & 255u) == LAMP_NONE {
        return sum;
    }
    let mist = scene.air.z * exp(-max(0., p.y - scene.air.x) / max(scene.air.y, 1e-3));
    let has_halo = mist > 0. && effect(EFFECT_ATMOSPHERE);
    // Start clear of the face's own texel in the height map.
    let from_face = p + n * 0.12;
    let from_px = from_face.xz * info.px_scale + info.px_bias;
    var start_open = true;
    var start_loaded = lamps.mapped == 0u;
    var done = false;
    for (var c = 0u; c < LAMP_CELL / 16u && !done; c++) {
        var chunk = chunk0;
        if c > 0u {
            chunk = lamps.cells[cell][c];
        }
        for (var w = 0u; w < 4u && !done; w++) {
            var word = chunk[w];
            for (var b = 0u; b < 4u; b++) {
                let index = word & 255u;
                if index == LAMP_NONE {
                    done = true;
                    break;
                }
                word >>= 8u;
                let lamp = lamps.lights[index];
                let way = lamp.at - p;
                let d2 = dot(way, way);
                // A pane or a flame shows the light it stands by.
                if glows && d2 < 1. {
                    sum.own = max(sum.own, lamp.light * (lamp.inv_strongest * lamp.own * smoothstep(1., 0.6, d2)));
                }
                let reach2 = lamp.reach * lamp.reach;
                let lit_possible = d2 < reach2 && dot(normal, way) > 0.;
                var halo_possible = false;
                var way_eye = 0.;
                var aside2 = 0.;
                var halo_r = 0.;
                if has_halo {
                    way_eye = dot(way, eye);
                    if way_eye > -0.6 {
                        let along = max(0., way_eye);
                        let perp = way - eye * along;
                        aside2 = dot(perp, perp);
                        halo_r = lamp.reach * 0.55;
                        halo_possible = aside2 < halo_r * halo_r;
                    }
                }
                if !lit_possible && !halo_possible {
                    continue;
                }
                // A window shines out of its wall, and neither lights nor shows in
                // the mist behind it.
                let to_lamp = way * inverseSqrt(max(d2, 1e-4));
                var side = 1.;
                if any(lamp.out != vec3f(0.)) {
                    // render::lamps::BEHIND is where this starts.
                    side = smoothstep(-LAMP_BEHIND, 0.55, -dot(to_lamp, lamp.out));
                    if side <= 0. {
                        continue;
                    }
                }
                var within = false;
                var walls_checked = lamp.walls == 0u;
                if halo_possible {
                    if !walls_checked {
                        let found = way_out(p, lamp);
                        if !found.open {
                            continue;
                        }
                        within = found.within;
                        walls_checked = true;
                    }
                    // The nearest the view ray above this point passes to the lamp.
                    let aside = sqrt(aside2);
                    let edge = max(0., 1. - aside / halo_r);
                    let ahead = smoothstep(-0.6, 0.4, way_eye);
                    sum.halo += lamp.light * (side * mist * ahead * edge * edge / (0.25 + aside));
                }
                if !lit_possible {
                    continue;
                }
                let facing = dot(normal, to_lamp);
                if facing <= 0. {
                    continue;
                }
                let rim = 1. - d2 * d2 / (reach2 * reach2);
                let arrives = side * rim * rim / (d2 + 0.35);
                var mirrored = 0.;
                if wet.shine > 0. {
                    // The image of a flame is as bright from further off, only smaller.
                    let image = side * rim * rim / (1. + 0.15 * d2);
                    mirrored = max(0., image * glint(wet, to_lamp, eye) - lamp.faint);
                }
                // Let light too faint to see fade out before it costs a shadow.
                let seen = max(0., facing * arrives - lamp.faint);
                if seen + mirrored <= 0. {
                    continue;
                }
                if !walls_checked {
                    let found = way_out(p, lamp);
                    if !found.open {
                        continue;
                    }
                    within = found.within;
                }
                var open = 1.;
                if !within {
                    if !start_loaded {
                        let start_limit = info.z_bias + (from_face.y + 0.08) * info.z_scale;
                        start_open = textureLoad(sky_map, vec2i(from_px), 0) >= start_limit;
                        start_loaded = true;
                    }
                    open = lamp_shadow(from_face, lamp.at, from_px, start_open, info);
                }
                sum.lit += lamp.light * (seen * open);
                sum.glint += lamp.light * (mirrored * open);
            }
        }
    }
    return sum;
}

fn lit_surface(s: Surface) -> vec4f {
    let dx = dpdx(s.relative);
    let dy = dpdy(s.relative);
    let footprint = max(length(dx), length(dy));
    let n = normalize(cross(dy, dx));
    let qx = dpdx(s.quad);
    let qy = dpdy(s.quad);
    let p = s.relative;
    let light = clip(scene.light, p);
    let uv = light.xy * vec2f(0.5, -0.5) + 0.5;
    let inside = all(uv >= vec2f(0.)) && all(uv <= vec2f(1.)) && light.z >= 0. && light.z <= 1.;
    let key = lighting();
    let sun_dir = normalize(key.direction);
    var rgb = s.pigment;
    var normal = n;
    var cavity = 1.;
    var sun = 1.;
    // How much of the surface soaks up rain as bare stone does (wetting).
    var bare = 0.;
    let finish = s.finish_flags & 255u;
    let glows = !IS_WATER && finish == GLOW;
    let material = select(finish, PLAIN, glows);
    // Painted materials: terrain grain and the stroke atlas.
    let painted = effect(EFFECT_MATERIALS);
    if IS_WATER {
        // Water surface: ripples, current streaks and foam.
        // The vertex paint carries current and depth, not colour.
        if effect(EFFECT_WATER) {
            let surface = water(p, s.current, s.pigment.b, footprint, n);
            rgb = surface.rgb;
            normal = surface.normal;
        } else {
            rgb = still_water(s.pigment.b);
        }
    } else if (material == GRASS || material == SCREE) && painted {
        let p = s.relative + vec3f(scene.origin.x, 0., scene.origin.y);
        // At regional zoom the small grass patches read as a grid.
        // Fade toward broader, rotated washes. Each grain fades on its own.
        let far = smoothstep(0.12, 0.32, footprint);
        var meadow = noise(p.xz * 0.24);
        if far > 0. {
            let wash = noise(vec2f(p.x + 0.52*p.z, p.z - 0.52*p.x) * 0.044);
            meadow = mix(meadow, 0.1 + 0.72 * wash, far * 0.86);
        }
        rgb += mix(vec3f(-0.15, -0.07, 0.02), vec3f(0.2, 0.09, -0.06), meadow);
        rgb += (grain(p.xz * 2.8, 2.8, footprint) - 0.5) * 0.08
            + (grain(p.xz * 8., 8., footprint) - 0.5) * 0.07;
        if material == SCREE {
            rgb += vec3f(-0.11, -0.07, 0.02) * far * smoothstep(1., 9., p.y);
            // Grass thins on scree and steep exposed rock. Keep grain
            // world-anchored so it doesn't swim while orbiting.
            let rough = grain(p.xz * 2.7 + p.y * vec2f(0.4,1.3), 2.7, footprint);
            let fleck = grain(floor(p.xz * 5. + p.y * vec2f(2.,-3.)) * 0.23, 5., footprint);
            let stone = mix(vec3f(0.34,0.34,0.33),vec3f(0.81,0.75,0.62),
                0.5*fleck + 0.25*rough + 0.25*meadow);
            // SCREE vertices encode bank wetness in green. Smooth the
            // bed and the first damp bank ring without replacing their colour.
            let wet = (BANK_GREEN - 255. * s.pigment.g) / BANK_WET_SPAN;
            normal = normalize(mix(n, vec3f(0.,1.,0.), smoothstep(0.1, 0.5, wet)));
            let exposure = 1. - normal.y + 0.20*(fleck - 0.5) + 0.13*smoothstep(5.,14.,p.y);
            bare = smoothstep(0.15,0.37,exposure);
            rgb = mix(rgb, stone, bare);
        }
        if windy() {
            // Grass shows its pale side where it bends: in broad fronts as
            // gusts cross it, and in ripples of its own from close by.
            let force = length(scene.wind.xy) / WIND_FULL;
            var ripple = 0.;
            if footprint < 0.4 {
                ripple = wave(p.xz, 2.3, 1300., scene.seconds) * (1. - smoothstep(0.12, 0.4, footprint));
            }
            let bent = force * (gust(p.xz, scene.seconds) + 0.35 * ripple);
            rgb += vec3f(0.13, 0.12, 0.05) * bent * (1. - bare);
        }
    } else if material != PLAIN && painted {
        var m: Mapping;
        if (s.finish_flags & MOVING_FLAG) == 0u {
            m = mapping(p, n, material);
        } else {
            // Invert the interpolated unit square to recover the two face
            // vectors in metres. This includes the leaf's top, sides, braces
            // and fittings without assuming any particular material.
            let det = qx.x * qy.y - qx.y * qy.x;
            let u = dx * qy.y - dy * qx.y;
            let v = dy * qx.x - dx * qy.x;
            let lengths = vec2f(length(u), length(v));
            // A collapsed basis has no recoverable direction. Keep the
            // face's own origin and suppress tangential relief.
            if abs(det) > 1e-12 && all(lengths > vec2f(1e-12)) {
                let t = s.quad * (lengths / abs(det));
                m = Mapping(t * 16., u * (sign(det) / lengths.x), v * (sign(det) / lengths.y));
            } else {
                m = Mapping();
            }
        }
        let mark = stroke(m.texels, i32(material) * 2, footprint);
        let tint = mark.tint;
        let relief = mark.relief;
        rgb = min(vec3f(1.), rgb * tint.rgb * (255. / 128.));
        let bump = relief.rgb * 255. - 128.;
        normal = normalize(m.u * bump.x + m.v * bump.y + n * bump.z);
        cavity = relief.a;
        // Slightly mute direct sun on the rougher strokes. No specular pass.
        sun = 1.06 - 0.12 * tint.a;
    }
    // Decode the sRGB swatch before lighting. The sRGB attachment encodes once.
    var color = select(pow((rgb + 0.055) / 1.055, vec3f(2.4)), rgb / 12.92, rgb <= vec3f(0.04045));
    if !IS_WATER
        && (material == DIRT || material == STONE || material == TILE || material == ROCK
            || (material == PLAIN && !glows))
    {
        bare = 1.;
    }
    let info = sky_info();
    let view_z = vec3f(scene.view.columns[0].z, scene.view.columns[1].z, scene.view.columns[2].z);
    let view_depth_per_m = length(view_z);
    let eye = -view_z / view_depth_per_m;
    let wet = wetting(p, n, normal, material, bare, footprint, info);
    if !IS_WATER && wet.soak > 1. {
        color = pow(color, vec3f(wet.soak)) * wet.dark;
    }
    let ndotl = dot(normal, sun_dir);
    var visibility = 1.;
    // Sun shadows. Off, the shadow pass isn't encoded and its map is stale.
    if effect(EFFECT_SHADOWS) && inside && any(key.direct > vec3f(0.)) {
        if ndotl > 0. || wet.pool > 0. {
            visibility = shadow_visibility(uv, light.z, n, sun_dir);
        } else {
            visibility = 0.;
        }
    }
    let direct = max(0., ndotl) * visibility * sun;
    let sky_open = sky_visibility(p, n, info);
    var indirect = key.ambient * (0.84 + 0.16 * normal.y) * sky_open;
    if effect(EFFECT_BOUNCE) {
        indirect += ground_bounce(key, normal, sun_dir);
    }
    let lamp = lamplight(p, n, normal, glows, wet, eye, info);
    var lit = color * cavity * (indirect + direct * key.direct + lamp.lit) + lamp.own;
    if wet.shine > 0. || wet.rings > 0. {
        // A wet surface mirrors the sky the more the flatter it is seen, and
        // what burns near it. In this view all of a flat face would mirror
        // the sun or the moon at once, so only standing water does.
        let grazing = pow(1. - max(dot(wet.normal, eye), 0.), 5.);
        let sheen = min(wet.sky * (1. + 20. * grazing) + 0.3 * wet.rings, 1.) * sky_open;
        lit += key.ambient * sheen + lamp.glint
            + key.direct * (visibility * wet.pool * glint(wet, sun_dir, eye));
    }
    if effect(EFFECT_ATMOSPHERE) {
        // The sine of the view's tilt; the ray rises toward the eye.
        let rise = max(eye.y, 0.05);
        lit = through_air(p, s.clip.z, view_depth_per_m, rise, lit) + lamp.halo;
    }
    lit *= scene.exposure;
    return vec4f(tone_map(lit), 1.);
}
