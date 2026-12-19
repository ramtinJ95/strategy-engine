struct Scene {
    view: mat4x4f,
    light: mat4x4f,
    sun: vec4f,
}
@group(0) @binding(0) var<uniform> scene: Scene;
@group(0) @binding(1) var shadow_map: texture_depth_2d;
@group(0) @binding(2) var shadow_sampler: sampler_comparison;
@group(0) @binding(3) var atlas: texture_2d_array<f32>;
@group(0) @binding(4) var brush: sampler;

const PLAIN = 0u;
const GRASS = 1u;
const TILE = 3u;
const OAK = 5u;
const SCREE = 10u;

struct Vertex {
    @location(0) world: vec3f,
    @location(1) paint: vec4f,
}

@vertex fn shadow(v: Vertex) -> @builtin(position) vec4f {
    return scene.light * vec4f(v.world, 1.);
}

struct Surface {
    @builtin(position) clip: vec4f,
    @location(0) world: vec3f,
    @location(1) @interpolate(flat) paint: vec4f,
    @location(2) relative: vec3f,
    @location(3) @interpolate(flat) anchor: vec3f,
}

// Centre the interpolant used for derivatives near the camera. Subtracting
// kilometre-sized interpolated positions loses the slopes of small facets.
// The orthographic view's two horizontal row projections are perpendicular.
fn relative(p: vec3f) -> vec3f {
    let v = scene.view;
    let a = vec2f(v[0].x, v[2].x);
    let b = vec2f(v[0].y, v[2].y);
    let q = p.xz + a * (v[3].x / dot(a,a)) + b * (v[3].y / dot(b,b));
    return vec3f(q.x, p.y, q.y);
}

@vertex fn project(v: Vertex) -> Surface {
    // Both triangles of a door quad start at the same corner. Use that
    // anchor on the rotating leaf; coplanar static parts share world zero.
    let anchor = select(vec3f(0), v.world, u32(round(v.paint.a * 255.)) == OAK);
    return Surface(scene.view * vec4f(v.world, 1.), v.world, v.paint, relative(v.world), anchor);
}

struct Body {
    @location(0) local: vec3f,
    @location(1) paint: vec4f,
    @location(2) swing_sole: vec2f,
    @location(3) center_width: vec4f,
    @location(4) heading_height_stride: vec4f,
}

fn pose(b: Body) -> vec3f {
    let f = b.heading_height_stride;
    let side = vec2f(-f.y, f.x);
    let along = b.local.z + b.swing_sole.x * f.w;
    let offset = (side * b.local.x + f.xy * along) * b.center_width.w;
    return b.center_width.xyz + vec3f(offset.x, b.local.y * f.z - b.swing_sole.y, offset.y);
}

@vertex fn body_shadow(b: Body) -> @builtin(position) vec4f {
    return scene.light * vec4f(pose(b), 1.);
}

@vertex fn body_project(b: Body) -> Surface {
    let world = pose(b);
    // Keep each box face's wash attached through the stride.
    return Surface(scene.view * vec4f(world, 1.), world, b.paint, relative(world), world);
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

struct Mapping {
    texels: vec2f,
    u: vec3f,
    v: vec3f,
}

fn mapping(p: vec3f, normal: vec3f, material: u32) -> Mapping {
    let up = vec3f(0,1,0);
    if abs(normal.y) < 0.001 {
        // Keep courses level across wall blocks, even when rotated.
        let u = normalize(cross(up, normal));
        return Mapping(vec2f(dot(p, u), p.y) * 16., u, up);
    }

    // Unfold the plane onto XZ without foreshortening. For an in-plane
    // step d, dot(n,d) = 0, so d.xz - k*d.y equals its projection onto
    // the orthonormal pair u,v. Only height multiplies the measured slope.
    let n = select(-normal, normal, normal.y > 0.);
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

@fragment fn shade(s: Surface) -> @location(0) vec4f {
    let dx = dpdx(s.relative);
    let dy = dpdy(s.relative);
    let footprint = max(length(dx), length(dy));
    let n = normalize(cross(dy, dx));
    let p = s.world;
    let light = scene.light * vec4f(p, 1.);
    let uv = light.xy * vec2f(0.5, -0.5) + 0.5;
    let inside = all(uv >= vec2f(0.)) && all(uv <= vec2f(1.)) && light.z >= 0. && light.z <= 1.;
    let visibility = select(1., textureSampleCompare(shadow_map, shadow_sampler, uv, light.z), inside);
    var rgb = s.paint.rgb;
    var normal = n;
    var cavity = 1.;
    var sun = 1.;
    let material = u32(round(s.paint.a * 255.));
    if material == GRASS || material == SCREE {
        // At regional zoom the small grass patches read as a grid.
        // Fade toward broader, rotated washes and suppress fine grain.
        let far = smoothstep(0.18, 0.5, footprint);
        let wash = noise(vec2f(p.x + 0.52*p.z, p.z - 0.52*p.x) * 0.044);
        let meadow = mix(noise(p.xz * 0.24), 0.1 + 0.72 * wash, far * 0.86);
        rgb += mix(vec3f(-0.15, -0.07, 0.02), vec3f(0.2, 0.09, -0.06), meadow);
        rgb += ((noise(p.xz * 2.8) - 0.5) * 0.08 + (noise(p.xz * 8.) - 0.5) * 0.07) * (1. - far);
        if material == SCREE {
            rgb += vec3f(-0.11, -0.07, 0.02) * far * smoothstep(1., 9., p.y);
            // Grass thins on scree and steep exposed rock. Keep grain
            // world-anchored so it doesn't swim while orbiting.
            let grain = noise(p.xz * 2.7 + p.y * vec2f(0.4,1.3));
            let fleck = noise(floor(p.xz * 5. + p.y * vec2f(2.,-3.)) * 0.23);
            let stone = mix(vec3f(0.34,0.34,0.33),vec3f(0.81,0.75,0.62),
                0.5*fleck + 0.25*grain + 0.25*meadow);
            let exposure = 1. - n.y + 0.20*(fleck - 0.5) + 0.13*smoothstep(5.,14.,p.y);
            rgb = mix(rgb, stone, smoothstep(0.15,0.37,exposure));
        }
    } else if material != PLAIN {
        let m = mapping(p - s.anchor, n, material);
        const side = 64.;
        let layer = i32(material) * 2;
        // Hold the middle of a magnified brush mark, with at least a
        // pixel of transition. Return to trilinear before minification.
        let span = footprint * 16.;
        let width = clamp(span, 0.3, 1.);
        let margin = vec2f(0.5 * width);
        let f = fract(m.texels);
        let edge = (f - clamp(f, margin, 1. - margin)) / width;
        let st = (floor(m.texels) + 0.5 + edge) / side;
        let lod = log2(max(1., span));
        let tint = textureSampleLevel(atlas, brush, st, layer, lod);
        let relief = textureSampleLevel(atlas, brush, st, layer + 1, lod);
        rgb = min(vec3f(1.), rgb * tint.rgb * (255. / 128.));
        let bump = relief.rgb * 255. - 128.;
        normal = normalize(m.u * bump.x + m.v * bump.y + n * bump.z);
        cavity = relief.a;
        // Slightly mute direct sun on the rougher strokes. No specular pass.
        sun = 1.06 - 0.12 * tint.a;
    }
    // Decode the sRGB swatch before lighting. The sRGB attachment encodes once.
    let color = select(pow((rgb + 0.055) / 1.055, vec3f(2.4)), rgb / 12.92, rgb <= vec3f(0.04045));
    let direct = max(0., dot(normal, scene.sun.xyz)) * visibility * sun;
    let sky = vec3f(0.44, 0.49, 0.60) * (0.84 + 0.16 * normal.y);
    return vec4f(color * cavity * (sky + direct * vec3f(0.93, 0.79, 0.54)), 1.);
}
