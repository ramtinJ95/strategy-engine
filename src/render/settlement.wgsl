// Mirror SceneUniform::pack. Both projections are orthographic, so
// their fourth rows carry light parameters instead of clip W.
struct Projection {
    columns: mat4x4f,
}
struct Scene {
    view: Projection,
    light: Projection,
    limb_scale: f32,
    sun_y: f32,
    origin: vec2f,
}
@group(0) @binding(0) var<uniform> scene: Scene;
@group(0) @binding(1) var shadow_map: texture_depth_2d;
@group(0) @binding(2) var shadow_sampler: sampler_comparison;
@group(0) @binding(3) var atlas: texture_2d_array<f32>;
@group(0) @binding(4) var brush: sampler;

fn clip(projection: Projection, p: vec3f) -> vec4f {
    return vec4f((projection.columns * vec4f(p, 1.)).xyz, 1.);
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

const PLAIN = 0u;
const GRASS = 1u;
const TILE = 3u;
const FOLIAGE = 8u;
const SCREE = 10u;

struct Vertex {
    @location(0) world: vec3f,
    @location(1) paint: vec4f,
}

// Only trees have an instance-rate stream. The ordinary project entry
// keeps its first_moving convention, including in pages adjacent to trees.
@group(0) @binding(5) var<uniform> directions: array<vec4f,350>;
override MIN_SCALE: f32;
override SCALE_STEP: f32;
override RIM_HEIGHT: f32;
override SHOULDER: f32;
override SHOULDER_RISE: f32;
override SPOKES: u32;
override FULL_PIXELS: f32;
override HIDDEN_PIXELS: f32;
override OPEN_PIXELS: f32;
override MERGED_PIXELS: f32;
override OAK_SCALE: f32;
override FIR_SCALE: f32;
struct Tree {
    @location(0) corner: vec4u,
    @location(1) root: vec4f,
    @location(2) branch: vec4f,
    @location(3) normal: vec4f,
    @location(4) base0: vec4f, @location(5) form0: vec4u,
    @location(6) base1: vec4f, @location(7) form1: vec4u,
    @location(8) base2: vec4f, @location(9) form2: vec4u,
    @location(10) base3: vec4f, @location(11) form3: vec4u,
    @location(12) base4: vec4f, @location(13) form4: vec4u,
}

// Signed-zero canonicalization makes the assembly's intermediate f32
// rounding observable on Metal and lavapipe (exact readback).
// Not guaranteed: WGSL has no precise, Naga emits no NoContraction and fast
// math can erase this. Expect up to ~1.4 mm drift at 9,900 m in that case;
// tree_vertices_match_full_precision_picks and shared_tree_budget catch it.
fn rounded(v: vec3f) -> vec3f {
    let bits = bitcast<vec3u>(v);
    return bitcast<vec3f>(select(bits, vec3u(0), bits == vec3u(0x80000000u)));
}

fn timber(t: Tree) -> vec3f {
    let k = t.corner;
    var c = t.root.xyz;
    var x = vec3f(t.root.w,0.,0.);
    var y = vec3f(0.,t.branch.x,0.);
    var z = vec3f(0.,0.,t.root.w);
    if k.y != 0u {
        let d = vec3f(unpack4xI8(k.y).xyz);
        let up = vec3f(0,1,0);
        c = rounded(vec3f(c.x,t.branch.y,c.z) + d*t.branch.z);
        x = d*t.branch.z + up*t.branch.w;
        y = cross(d,up)*t.normal.z;
        z = d*t.normal.x + up*t.normal.y;
        let retain = smoothstep(HIDDEN_PIXELS,FULL_PIXELS,t.normal.z*scene.limb_scale);
        c = rounded(c - x*(1.-retain));
        x *= retain;
        y *= retain;
        z *= retain;
    }
    let axes = array(x,y,z,-x,-y,-z);
    let i = unpack4xU8(k.z);
    let o = rounded(c + axes[i.x]);
    return rounded(rounded(o + axes[i.y]) + axes[i.z]);
}

fn midpoint(a:vec3f, b:vec3f) -> vec3f {
    return rounded(a + b) * 0.5;
}

fn lift(p:vec3f, elevation:f32) -> vec3f {
    var v = rounded(p);
    v.y += elevation;
    return rounded(v);
}

struct CrownPoint {
    original: vec3f,
    folded: vec3f,
}

fn crown_point(b:vec4f, f:vec4u, point:u32, fir:bool, elevation:f32, fold:bool) -> CrownPoint {
    let h = bitcast<f32>(f.x);
    var p = b.xyz;
    if point==1u {
        p.y += h;
    } else if point>=2u {
        let i = (point-2u)%SPOKES;
        let rot = SPOKES*f.y+i;
        let pair = directions[rot/2u];
        let d = select(pair.xy,pair.zw,rot%2u==1u);
        let roll = f32((f.z>>(4u*i))&15u);
        let scale = rounded(vec3f(MIN_SCALE) + rounded(vec3f(roll*SCALE_STEP))).x;
        let spoke = rounded(vec3f(b.w*d.x,0.,b.w*d.y));
        let offset = vec3f(spoke.x*scale, select(h*RIM_HEIGHT,0.,fir), spoke.z*scale);
        p = rounded(p + rounded(offset));
        if point>=2u+SPOKES || fold {
            let shoulder = rounded(b.xyz*(1.-SHOULDER)) + rounded(p*SHOULDER);
            let upper = lift(rounded(shoulder) + rounded(vec3f(0.,h*SHOULDER_RISE,0.)),elevation);
            if fold {
                // Both points use the same radial roll. Keep the rim's
                // footprint halfway up the shoulder without a second lookup.
                let rim = lift(p,elevation);
                let folded = vec3f(rim.x,midpoint(rim,upper).y,rim.z);
                return CrownPoint(select(rim,upper,point>=2u+SPOKES),folded);
            }
            return CrownPoint(upper,upper);
        }
    }
    let v = lift(p,elevation);
    return CrownPoint(v,v);
}

fn tree_vertex(t: Tree) -> Vertex {
    let k = t.corner;
    if k.x == 0u {
        return Vertex(timber(t),unpack4x8unorm(k.w));
    }
    let fir = k.x==2u;
    let b = array(t.base0,t.base1,t.base2,t.base3,t.base4)[k.y];
    let f = array(t.form0,t.form1,t.form2,t.form3,t.form4)[k.y];
    // A small tree beside a larger neighbour still uses the long index
    // list. Merge both ends to exactly the same point before the page
    // can drop the resulting zero-area faces, in either pass.
    let mate = k.w >> 1u;
    let diameter = select(t.normal.z * scene.limb_scale * OAK_SCALE,
                          t.base0.w * scene.limb_scale * FIR_SCALE, fir);
    let merging = mate != 0u && diameter < OPEN_PIXELS;
    let fold = merging && !fir && k.y != 4u;
    let point = crown_point(b,f,k.z,fir,t.normal.w,fold);
    var p = point.original;
    if merging {
        var middle = point.folded;
        if !fold {
            let q = crown_point(b,f,mate,fir,t.normal.w,false).original;
            middle = midpoint(p,q);
        }
        if diameter <= MERGED_PIXELS {
            p = middle;
        } else {
            // Interpolate the local displacement. A weighted sum of two
            // large world positions can push even an unchanged axis out
            // of the physical crown bounds on lavapipe.
            let weight = smoothstep(MERGED_PIXELS,OPEN_PIXELS,diameter);
            p = rounded(middle + rounded((p-middle)*weight));
        }
    }
    return Vertex(p,unpack4x8unorm(select(f.w,t.form0.w,(k.w & 1u)!=0u)));
}

@vertex fn tree_shadow(t: Tree) -> @builtin(position) vec4f {
    return clip(scene.light, relative(tree_vertex(t).world));
}

@vertex fn tree_project(t: Tree) -> Surface {
    let v = tree_vertex(t);
    let p = relative(v.world);
    let finish = u32(round(v.paint.a*255.));
    return Surface(clip(scene.view, p),p,v.paint.rgb,vec2f(0.),finish);
}

fn relative(p: vec3f) -> vec3f {
    return p - vec3f(scene.origin.x, 0., scene.origin.y);
}

@vertex fn shadow(v: Vertex) -> @builtin(position) vec4f {
    return clip(scene.light, relative(v.world));
}

struct Surface {
    @builtin(position) clip: vec4f,
    @location(0) relative: vec3f,
    @location(1) @interpolate(flat) pigment: vec3f,
    @location(2) quad: vec2f,
    @location(3) @interpolate(flat) finish_flags: u32,
}

@vertex fn project(v: Vertex, @builtin(vertex_index) index: u32,
                   @builtin(instance_index) first_moving: u32) -> Surface {
    let p = relative(v.world);
    // Keep the moving bit above the flat finish byte. At an MSAA edge
    // the pixel centre can be outside the quad, so its UV isn't a flag.
    var flags = u32(round(v.paint.a * 255.));
    var quad = vec2f(0.);
    if index >= first_moving {
        flags |= 1u << 8u;
        let corner = (index - first_moving) % 4u;
        quad = array(vec2f(0,0), vec2f(1,0), vec2f(1,1), vec2f(0,1))[corner];
    }
    return Surface(clip(scene.view, p), p, v.paint.rgb, quad, flags);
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
    return clip(scene.light, relative(pose(b)));
}

@vertex fn body_project(b: Body) -> Surface {
    let p = relative(pose(b));
    let finish = u32(round(b.paint.a * 255.));
    return Surface(clip(scene.view, p), p, b.paint.rgb, vec2f(0.), finish);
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

struct Tile {
    origin: vec2i,
    level: u32,
    pad: u32,
    grades: array<u32,576>,
}
struct Wear {
    decks: array<vec4f,16>,
    tiles: array<Tile>,
}
@group(0) @binding(6) var<storage, read> wear: Wear;

@fragment fn shade_worn(s: Surface) -> @location(0) vec4f {
    var face = s;
    let tag = s.finish_flags;
    if tag >= 128u && tag < 256u {
        // Low three bits: ground plain, span meadow/road, unused,
        // span tread, ground meadow/road/scree. Bits 3..6: span index.
        let kind = tag & 7u;
        face.finish_flags = array(PLAIN, GRASS, 2u, 0u, 4u, GRASS, 2u, SCREE)[kind];
        let xz = s.relative.xz + scene.origin;
        let index = (tag >> 3u) & 15u;
        let deck = wear.decks[index];
        // The shoulder mesh includes the bank; grade strokes straddle
        // the same closed rim. Treads belong to the span past the rim.
        let on_deck = all(xz >= deck.xy) && all(xz <= deck.zw);
        let level = select(0u, index+1u, kind == 4u || ((kind == 1u || kind == 2u) && on_deck));
        for (var i = 0u; i < arrayLength(&wear.tiles); i++) {
            let p = vec2i(floor(xz)) - wear.tiles[i].origin;
            if level == wear.tiles[i].level && all(p >= vec2i(0)) && all(p < vec2i(48)) {
                let cell = u32(p.y * 48 + p.x);
                let word = wear.tiles[i].grades[cell / 4u];
                let grade = (word >> (8u * (cell % 4u))) & 255u;
                const worn = vec3f(0.26, 0.17, 0.10);
                const strength = 0.25;
                face.pigment = mix(s.pigment, worn, strength * f32(grade));
                break;
            }
        }
    }
    return lit(face);
}

@fragment fn shade(s: Surface) -> @location(0) vec4f {
    return lit(s);
}

fn lit(s: Surface) -> vec4f {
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
    let visibility = select(1., textureSampleCompare(shadow_map, shadow_sampler, uv, light.z), inside);
    var rgb = s.pigment;
    var normal = n;
    var cavity = 1.;
    var sun = 1.;
    let material = s.finish_flags & 255u;
    if material == GRASS || material == SCREE {
        let p = s.relative + vec3f(scene.origin.x, 0., scene.origin.y);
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
        var m: Mapping;
        if s.finish_flags <= 255u {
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
    let key = lighting();
    let sun_dir = normalize(key.direction);
    let direct = max(0., dot(normal, sun_dir)) * visibility * sun;
    let sky = key.ambient * (0.84 + 0.16 * normal.y);
    return vec4f(color * cavity * (sky + direct * key.direct), 1.);
}
