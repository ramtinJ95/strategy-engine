struct Scene {
    view: mat4x4f,
    light: mat4x4f,
    sun: vec4f,
}
@group(0) @binding(0) var<uniform> scene: Scene;
@group(0) @binding(1) var shadow_map: texture_depth_2d;
@group(0) @binding(2) var shadow_sampler: sampler_comparison;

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
}

@vertex fn project(v: Vertex) -> Surface {
    return Surface(scene.view * vec4f(v.world, 1.), v.world, v.paint);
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
    return Surface(scene.view * vec4f(world, 1.), world, b.paint);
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

fn pigment(s: Surface, n: vec3f) -> vec3f {
    // Surface codes match the fourth pigment byte in mesh.rs.
    let p = s.world;
    let footprint = max(length(dpdx(p)), length(dpdy(p)));
    var rgb = s.paint.rgb;
    let material = u32(round(s.paint.a * 255.));
    switch material {
        case 1u, 10u: {
            // At regional zoom the small grass patches read as a grid.
            // Fade toward broader, rotated washes and suppress fine grain.
            let far = smoothstep(0.18, 0.5, footprint);
            let wash = noise(vec2f(p.x + 0.52*p.z, p.z - 0.52*p.x) * 0.044);
            let meadow = mix(noise(p.xz * 0.24), 0.1 + 0.72 * wash, far * 0.86);
            rgb += mix(vec3f(-0.15, -0.07, 0.02), vec3f(0.2, 0.09, -0.06), meadow);
            rgb += ((noise(p.xz * 2.8) - 0.5) * 0.08 + (noise(p.xz * 8.) - 0.5) * 0.07) * (1. - far);
            if material == 10u {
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
        }
        case 2u: {
            rgb += (noise(p.xz * 4.) - 0.5) * 0.13;
        }
        case 3u: {
            var tile = p.xz * vec2f(3.2, 2.6);
            tile.x += floor(tile.y) * 0.5;
            let edge = min(fract(tile.x), fract(tile.y));
            let scale = (0.90 + hash(floor(tile)) * 0.22) * mix(0.72, 1., smoothstep(0., 0.13, edge));
            rgb *= mix(scale, 0.97, smoothstep(0.04, 0.24, footprint));
        }
        case 4u: {
            var brick = vec2f(p.x+p.z, p.y) * vec2f(1.4, 3.);
            if abs(n.y) > 0.9 { brick = p.xz * 1.8; }
            brick.x += floor(brick.y) * 0.5;
            let edge = min(fract(brick.x), fract(brick.y));
            rgb *= (0.91 + hash(floor(brick)) * 0.17) * mix(0.8, 1., smoothstep(0., 0.085, edge));
        }
        case 5u: {
            let u = (p.x + p.z) * 5.;
            rgb *= mix(0.64, 1., smoothstep(0., 0.08, fract(u))) + 0.14 * hash(vec2f(floor(u),0.));
        }
        case 6u: {
            let ripples = noise(p.xz * vec2f(2.,11.));
            rgb += vec3f(0.18 * ripples - 0.06 + 0.24 * smoothstep(0.82,1.,ripples));
        }
        case 7u: {
            let row = floor(p.z * 4.);
            let plank = vec2f(p.x * 0.42 + hash(vec2f(row, 2.)), p.z * 4.);
            let edge = min(fract(plank.x) * 9., fract(plank.y));
            let grain = noise(p.xz * vec2f(2., 38.)) * 0.1;
            let shade = (0.86 + hash(floor(plank)) * 0.17 + grain)
                      * mix(0.55, 1., smoothstep(0., 0.082, edge));
            rgb *= mix(shade, 0.96, smoothstep(0.035, 0.16, footprint));
        }
        case 8u, 9u: {
            // Break up leaf clusters and weathered rock at 16 samples/m.
            // Lose the fine flecks before they shimmer at map scale.
            let cell = floor(p * 16.);
            let uv = cell.xz + cell.y * vec2f(0.52, -0.75);
            let mottling = noise(uv * 0.23);
            let flecks = (hash(uv) - 0.5) * (1. - smoothstep(0.03, 0.09, footprint));
            if material == 8u {
                rgb *= 0.78 + mottling * 0.44 + flecks * 0.18;
            } else {
                let moss = smoothstep(0.46, 0.76, mottling) * max(0., n.y);
                rgb = mix(rgb, vec3f(0.40, 0.48, 0.23), moss) + flecks * 0.10;
            }
        }
        default: {}
    }
    // Decode the sRGB swatch before lighting. The sRGB attachment encodes once.
    return select(pow((rgb + 0.055) / 1.055, vec3f(2.4)), rgb / 12.92, rgb <= vec3f(0.04045));
}

@fragment fn shade(s: Surface) -> @location(0) vec4f {
    let normal = normalize(cross(dpdy(s.world), dpdx(s.world)));
    let light = scene.light * vec4f(s.world, 1.);
    let uv = light.xy * vec2f(0.5, -0.5) + 0.5;
    let inside = all(uv >= vec2f(0.)) && all(uv <= vec2f(1.)) && light.z >= 0. && light.z <= 1.;
    let visibility = select(1., textureSampleCompare(shadow_map, shadow_sampler, uv, light.z), inside);
    let direct = max(0., dot(normal, scene.sun.xyz)) * visibility;
    let sky = vec3f(0.44, 0.49, 0.60) * (0.84 + 0.16 * normal.y);
    return vec4f(pigment(s,normal) * (sky + direct * vec3f(0.93, 0.79, 0.54)), 1.);
}
