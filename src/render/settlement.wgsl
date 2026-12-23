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
    // Presentation seconds, wrapped at render::MOTION_PERIOD. Never sim time.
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
@group(0) @binding(0) var<uniform> scene: Scene;
@group(0) @binding(1) var shadow_map: texture_depth_2d;
@group(0) @binding(2) var shadow_sampler: sampler_comparison;
@group(0) @binding(3) var atlas: texture_2d_array<f32>;
@group(0) @binding(4) var brush: sampler;
// The sky pass: the highest surface over each texel of a level square
// around the camera target, and its frame, whose light projection is the
// top-down view (Renderer::sky_frame).
@group(0) @binding(7) var sky_map: texture_depth_2d;
@group(0) @binding(8) var<uniform> sky: Scene;
// The same map without what moves.
@group(0) @binding(10) var sky_still: texture_depth_2d;
// That again as the leaning rain sees it: where each drop lands.
@group(0) @binding(11) var rain_map: texture_depth_2d;

// Mirror render::lamps: the lights that burn in this view, and a grid over
// the sky pass's square whose cells list those that reach them.
const LAMP_GRID = 40u;
// Lights a cell can list, a byte each.
const LAMP_CELL = 32u;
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
    lights: array<Lamp, 255>,
    walls: array<Wall, 1024>,
    cells: array<array<vec4u, LAMP_CELL / 16u>, LAMP_GRID * LAMP_GRID>,
}
@group(0) @binding(9) var<storage, read> lamps: Lamps;

// Whether the effect with this render::effects::EFFECTS flag is drawn.
fn effect(flag: u32) -> bool {
    return (scene.effects_off & flag) == 0u;
}

fn clip(projection: Projection, p: vec3f) -> vec4f {
    return vec4f((projection.columns * vec4f(p, 1.)).xyz, 1.);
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

// Whether any wind blows in this picture.
fn windy() -> bool {
    return effect(512u) && any(scene.wind.xy != vec2f(0.));
}

// A wave of -1 to 1 running downwind over the ground, `metres` from crest to
// crest, that passes a place `turns` times in render::MOTION_PERIOD. It only
// ever runs along the two nearest of eight set directions, by how near each
// is. So when the wind turns or drops nothing jumps, however far out or late
// it is: neither place nor time is multiplied by the wind.
fn wave(at: vec2f, metres: f32, turns: f32, seconds: f32) -> f32 {
    const EIGHTH = 0.7853982;
    const FULL = 6.2831853;
    let turn = atan2(scene.wind.y, scene.wind.x) / EIGHTH;
    // Bent crests, or the ground looks combed.
    let phase = 0.7 * noise(at * 1.1 / metres + turns) - fract(turns * seconds / 1024.);
    var sum = 0.;
    for (var i = 0.; i < 2.; i += 1.) {
        let way = floor(turn) + i;
        let along = dot(at, vec2f(cos(way * EIGHTH), sin(way * EIGHTH))) / metres;
        sum += (1. - abs(turn - way)) * sin(FULL * (fract(along) + phase));
    }
    return sum;
}

// What a gust makes of the wind at a place in the world, as a share of it.
fn gust(at: vec2f, seconds: f32) -> f32 {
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

// A tall thing rooted at `root` bends downwind, the more the higher, and
// swings back and forth at its own time.
fn sway(p: vec3f, root: vec3f) -> vec3f {
    if !windy() {
        return p;
    }
    let high = max(p.y - root.y, 0.);
    let bend = high * high / (high + 4.);
    let own = hash(root.xz * 0.37) + hash(root.zx * 0.21);
    let swing = sin(6.2831853 * (fract(370. * scene.seconds / 1024.) + own));
    let flutter = sin(6.2831853 * (fract(1130. * scene.seconds / 1024.) + own)
        + dot(p, vec3f(1.7, 0.9, 1.3)));
    let blow = wind_at(root.xz);
    let push = blow * (bend * 0.009 * (1. + 0.6 * swing) + min(high, 3.) * 0.004 * flutter);
    return p + vec3f(push.x, 0., push.y);
}

// What hangs swings from its top edge, `drop` metres above the point, and
// flutters as the wind runs along it.
fn hung(p: vec3f, drop: f32) -> vec3f {
    if drop <= 0. || !windy() {
        return p;
    }
    let blow = wind_at(p.xz);
    let run = dot(p, vec3f(2.9, 0., 2.3));
    let beat = 0.4 * sin(6.2831853 * fract(1010. * scene.seconds / 1024.) + run)
        + 0.25 * sin(6.2831853 * fract(2370. * scene.seconds / 1024.) - 1.9 * run);
    let push = blow * (0.08 + 0.08 * beat);
    // Never longer than it is: far out it also comes up.
    let far = push / sqrt(1. + dot(push, push));
    return p + vec3f(far.x, 1. - sqrt(1. - dot(far, far)), far.y) * drop;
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
const DIRT = 2u;
const TILE = 3u;
const STONE = 4u;
const WATER = 6u;
const FOLIAGE = 8u;
const ROCK = 9u;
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

// The trunk stands on its beam's lower end.
fn swaying(t: Tree, p: vec3f) -> vec3f {
    return relative(sway(p, t.root.xyz - vec3f(0., t.branch.x, 0.)));
}

@vertex fn tree_shadow(t: Tree) -> @builtin(position) vec4f {
    return clip(scene.light, swaying(t, tree_vertex(t).world));
}

@vertex fn tree_project(t: Tree) -> Surface {
    let v = tree_vertex(t);
    let p = swaying(t, v.world);
    let finish = u32(round(v.paint.a*255.));
    return Surface(clip(scene.view, p),p,v.paint.rgb,vec2f(0.),finish,vec2f(0.));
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
    // Mirror finish::CURRENT_STEP, in m/s per paint step.
    const CURRENT_STEP = 0.04;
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
        flags |= 1u << 8u;
        let corner = (index - first_moving) % 4u;
        quad = array(vec2f(0,0), vec2f(1,0), vec2f(1,1), vec2f(0,1))[corner];
    }
    return Surface(clip(scene.view, p), p, v.paint.rgb, quad, flags, current(v.paint, flags));
}

struct Block {
    @location(0) center: vec3f,
    @location(1) paint: vec4f,
    @location(2) x: vec3f,
    @location(3) y: vec3f,
    @location(4) z: vec3f,
}

fn block_corner(b: Block, i: u32) -> vec3f {
    let z = select(-b.z, b.z, (i & 4u) != 0u);
    let y = select(-b.y, b.y, (i & 2u) != 0u);
    let x = select(-b.x, b.x, (i & 1u) != 0u);
    return relative(b.center + z + y + x);
}

fn block_sun(b: Block, i: u32) -> vec4f {
    return clip(scene.light, block_corner(b, i));
}

// A solid kit surface: its paint's alpha carries the finish.
fn solid(p: vec3f, paint: vec4f) -> Surface {
    let finish = u32(round(paint.a*255.));
    return Surface(clip(scene.view, p),p,paint.rgb,vec2f(0.),finish,current(paint, finish));
}

fn block_surface(b: Block, i: u32) -> Surface {
    return solid(block_corner(b, i), b.paint);
}

@vertex fn block_shadow(b: Block, @builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return block_sun(b, i);
}

@vertex fn block_project(b: Block, @builtin(vertex_index) i: u32) -> Surface {
    return block_surface(b, i);
}

// A shared part placement (mesh::Placed): its frame as a rest pose, the
// hub and rate in rad/s, the unit axle and the phase (the angle at time
// zero), then its wall paint.
struct Placed {
    @location(0) center: vec3f,
    @location(1) paint: vec4f,
    @location(2) x: vec3f,
    @location(3) y: vec3f,
    @location(4) z: vec3f,
    @location(5) spin: vec4f,
    @location(6) axle: vec4f,
    @location(7) wall: vec4f,
}

// One corner of a shared part (mesh::PartVertex): a fraction of the
// frame's half-extents plus metres along the frame's unit axes.
struct PartCorner {
    @location(8) anchor: vec3f,
    @location(9) offset: vec3f,
    @location(10) paint: vec4f,
    // The height it hangs from, in the same measure, and 1 if it is stiff.
    @location(11) hangs: vec3f,
}

// Rotate v about the unit axis a by the angle with cosine c and sine s.
fn about(v: vec3f, a: vec3f, c: f32, s: f32) -> vec3f {
    return v * c + cross(a, v) * s + a * dot(a, v) * (1. - c);
}

// Rates are whole turns per wrap of the clock, so the pose never jumps.
// Reduce the angle before the trigonometry, which is only accurate near 0.
fn turned(t: Placed) -> Block {
    let full = 6.2831853;
    let angle = t.spin.w * scene.seconds + t.axle.w;
    let turn = angle - full * floor(angle / full);
    let c = cos(turn);
    let s = sin(turn);
    let hub = t.spin.xyz;
    let a = t.axle.xyz;
    return Block(hub + about(t.center - hub, a, c, s), t.paint,
                 about(t.x, a, c, s), about(t.y, a, c, s), about(t.z, a, c, s));
}

// A stiff piece turns as one about its hinge, `drop` metres above the point
// along the part's x: every corner by the wind at the part's middle.
fn swung(b: Block, p: vec3f, drop: f32) -> vec3f {
    if !windy() {
        return p;
    }
    let along = normalize(b.x);
    let up = normalize(b.y);
    let out = normalize(b.z);
    let blow = wind_at(b.center.xz);
    let own = hash(b.center.xz * 0.37);
    let beat = sin(6.2831853 * (fract(610. * scene.seconds / 1024.) + own));
    // Across the board it leans and swings; from the side it only rocks.
    let turn = clamp(dot(blow, out.xz) * (0.05 + 0.03 * beat) + length(blow) * 0.008 * beat, -0.9, 0.9);
    let hinge = p + up * drop - out * dot(p - b.center, out);
    return hinge + about(p - hinge, along, cos(turn), -sin(turn));
}

fn part_corner(b: Block, v: PartCorner) -> vec3f {
    let p = b.center + b.x * v.anchor.x + b.y * v.anchor.y + b.z * v.anchor.z
        + normalize(b.x) * v.offset.x + normalize(b.y) * v.offset.y + normalize(b.z) * v.offset.z;
    let drop = length(b.y) * (v.hangs.x - v.anchor.y) + v.hangs.y - v.offset.y;
    if v.hangs.z > 0. {
        return relative(swung(b, p, drop));
    }
    return relative(hung(p, drop));
}

@vertex fn part_shadow(t: Placed, v: PartCorner) -> @builtin(position) vec4f {
    return clip(scene.light, part_corner(turned(t), v));
}

@vertex fn part_project(t: Placed, v: PartCorner) -> Surface {
    let b = turned(t);
    let p = part_corner(b, v);
    // Mirror mesh::PLACED_SLOT and WALL_SLOT.
    let slot = u32(round(v.paint.a * 255.));
    var paint = v.paint;
    if slot == 255u {
        paint = b.paint;
    } else if slot == 254u {
        paint = t.wall;
    }
    return solid(p, paint);
}

struct Body {
    @location(0) local: vec3f,
    @location(1) paint: vec4f,
    @location(2) ankle_arm: vec2f,
    @location(3) center: vec3f,
    @location(4) size: vec2u,
    @location(5) heading: vec2f,
    @location(6) outfit: u32,
    @location(7) feet: vec2u,
    // How far cloth has come below what it hangs from, as a share of height.
    @location(8) hangs: vec2f,
}

fn foot(word: u32) -> vec3f {
    let bits = bitcast<i32>(word);
    return vec3f(f32(extractBits(bits, 0u, 10u)), f32(extractBits(bits, 10u, 10u)),
                 f32(extractBits(bits, 20u, 12u))) / vec3f(1024., 1024., 2560.);
}

fn pose(b: Body) -> vec3f {
    let f = b.heading;
    let side = vec2f(-f.y, f.x);
    let size = vec2f(b.size) / 10000.;
    let width = size.x;
    let left = foot(b.feet.x);
    let right = foot(b.feet.y);
    var p = b.local * size.xyx;
    if b.paint.a >= 128. / 255. {
        let cut = f32(b.outfit >> 30u);
        p.x *= 0.87 + cut * 0.09;
        p.z *= 0.91 + cut * 0.06;
    }
    if b.ankle_arm.x != 0. {
        let anchor = select(left, right, b.ankle_arm.x > 0.);
        p.x += anchor.y;
        p.z = anchor.x + b.local.z * min(width / 0.6, 1.);
        p.y += anchor.z;
    } else {
        p.z += b.ankle_arm.y * (left.x - right.x) * 0.25;
    }
    let offset = side * p.x + f * p.z;
    return hung(b.center + vec3f(offset.x, p.y, offset.y), b.hangs.x * size.y);
}

@vertex fn body_shadow(b: Body) -> @builtin(position) vec4f {
    return clip(scene.light, relative(pose(b)));
}

@vertex fn body_project(b: Body, @builtin(vertex_index) index: u32) -> Surface {
    return dressed(relative(pose(b)), b.paint, b.outfit, index);
}

// Tunic and cap swatches take the instance's dyes.
fn dressed(p: vec3f, paint: vec4f, outfit: u32, index: u32) -> Surface {
    let finish = u32(round(paint.a * 255.));
    var rgb = paint.rgb;
    if (finish & 192u) != 0u {
        let dye = outfit >> select(0u, 15u, (finish & 128u) != 0u);
        rgb = vec3f(vec3u(dye, dye >> 5u, dye >> 10u) & vec3u(31u)) / 31.;
    }
    // Expanded ABC / ACD faces use the same local 16 px/m mapping as doors.
    let quad = array(vec2f(0,0), vec2f(1,0), vec2f(1,1),
                     vec2f(0,0), vec2f(1,1), vec2f(0,1))[index % 6u];
    return Surface(clip(scene.view, p), p, rgb, quad, (finish & ~192u) | 256u, vec2f(0.));
}

struct Rigid {
    @location(0) local: vec3f,
    @location(1) paint: vec4f,
    @location(8) hub: vec2f,
    @location(3) center: vec3f,
    @location(4) forward: vec4f,
    @location(5) rolled: f32,
    @location(6) outfit: u32,
}

fn place(r: Rigid) -> vec3f {
    var p = r.local;
    // A wheel rolls without slipping: it turns by distance over radius,
    // and its radius is the height of its hub above the ground.
    if r.hub.x > 0. {
        let a = r.rolled / r.hub.x;
        let q = p.yz - r.hub;
        p = vec3f(p.x, r.hub + vec2f(cos(a) * q.x - sin(a) * q.y, sin(a) * q.x + cos(a) * q.y));
    }
    let f = normalize(r.forward.xyz);
    let side = normalize(vec3f(-f.z, 0., f.x));
    return r.center + side * p.x + cross(side, f) * p.y + f * p.z;
}

@vertex fn rigid_shadow(r: Rigid) -> @builtin(position) vec4f {
    return clip(scene.light, relative(place(r)));
}

@vertex fn rigid_project(r: Rigid, @builtin(vertex_index) index: u32) -> Surface {
    return dressed(relative(place(r)), r.paint, r.outfit, index);
}

// Noise at `cells` lattice cells per metre, faded to its mean before a
// pixel spans a whole cell. Finer than that it can only flicker as the
// view pans or zooms.
fn grain(q: vec2f, cells: f32, footprint: f32) -> f32 {
    return mix(noise(q), 0.5, smoothstep(0.5, 1., footprint * cells));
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
    const side = 64.;
    let span = footprint * 16.;
    let width = clamp(span, 0.3, 1.);
    let margin = vec2f(0.5 * width);
    let f = fract(texels);
    let edge = (f - clamp(f, margin, 1. - margin)) / width;
    let st = (floor(texels) + 0.5 + edge) / side;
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
        streak += streaks(world + shift * 7. - travel, along) * w;
    }
    // Streak contrast collapses with the blend; restore its spread.
    streak = 0.5 + (streak - 0.5) * (1. + 0.6 * (1. - abs(2. * weight - 1.)));
    var rgb = still_water(shade);
    rgb *= mix(vec3f(1.), tint.rgb * (255. / 128.), 0.3 + 0.7 * agitation);
    let near = 1. - smoothstep(0.2, 0.7, footprint);
    let crest = smoothstep(0.55, 0.8, streak) * agitation * near;
    rgb = mix(rgb, WATER_CREST, crest * CREST_STRENGTH + agitation * (1. - near) * 0.12);
    rgb = mix(rgb, WATER_SHEEN, (1. - agitation) * SHEEN_STRENGTH);
    let bump = (relief.rgb * 255. - 128.) * vec3f(vec2f(0.25 + 0.75 * agitation), 1.);
    var normal = normalize(m.u * bump.x + m.v * bump.y + n * bump.z);
    if windy() {
        // The wind raises its own waves, whatever the current does under
        // them, and a gust darkens the water as it crosses it.
        let blow = wind_at(world) / 8.;
        let force = length(blow);
        let fine = 1. - smoothstep(0.12, 0.45, footprint);
        let swell = wave(world, 2.7, 700., scene.seconds) * (1. - smoothstep(0.4, 1.2, footprint))
            + 0.6 * wave(world, 1.1, 1240., scene.seconds) * fine;
        rgb *= 1. + 0.14 * force * swell - 0.12 * force * gust(world, scene.seconds);
        rgb = mix(rgb, WATER_CREST, 0.35 * fine * force * smoothstep(0.9, 1.5, swell));
        normal = normalize(normal + vec3f(blow.x, 0., blow.y) * (0.22 * swell));
    }
    return Water(min(rgb, vec3f(1.)), normal);
}

// A small contact-hardening filter in light space. Work in metres: the fitted
// orthographic map changes scale and aspect with the clock and camera.
fn shadow_visibility(uv: vec2f, z: f32, n: vec3f, sun_dir: vec3f) -> f32 {
    let rows = transpose(scene.light.columns);
    let scale = vec2f(length(rows[0].xyz), length(rows[1].xyz));
    let uv_per_m = 0.5 * scale;
    let depth_per_m = length(rows[2].xyz);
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
    let slope = vec2f(dot(n, rows[0].xyz), -dot(n, rows[1].xyz)) / (scale * facing);
    // At grazing incidence even a small kernel spans a long strip of wall.
    let reach = min(vec2f(0.13), 2.5 / (size * uv_per_m)) * smoothstep(0.1, 0.35, facing);
    let taps = array(vec2f(1,0), vec2f(0,1), vec2f(-1,0), vec2f(0,-1),
                     vec2f(0.53,0.53), vec2f(-0.53,0.53), vec2f(-0.53,-0.53), vec2f(0.53,-0.53));
    var gap = 0.;
    for (var i = 0u; i < 4u; i++) {
        let step = taps[i] * reach;
        let pixel = clamp((uv + step * uv_per_m) * size, vec2f(0.), size - 1.);
        let blocker = textureLoad(shadow_map, vec2i(pixel), 0);
        gap = max(gap, (depth - blocker) / depth_per_m + dot(slope, step));
    }
    // Keep the original bilinear comparison at contact. Distant roofs and
    // crowns cast a broader penumbra; no per-frame jitter or history.
    if gap <= 0.15 {
        return centre;
    }
    let radius = reach * smoothstep(0.15, 3.5, gap);
    var sum = 2. * centre;
    for (var i = 0u; i < 8u; i++) {
        let step = taps[i] * radius;
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler,
            uv + step * uv_per_m, depth + dot(slope, step) * depth_per_m);
    }
    return sum * 0.1;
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
fn sky_visibility(p: vec3f, n: vec3f) -> f32 {
    // Sky visibility. Off, the sky pass isn't encoded and its map is stale.
    if !effect(32u) {
        return 1.;
    }
    let rows = transpose(sky.light.columns);
    let size = vec2f(textureDimensions(sky_map));
    let texel = 2. / (rows[0].x * size.x);
    let range = -1. / rows[2].y;
    let top = rows[2].w * range;
    let rim = clip(sky.light, p).xy;
    let strength = (1. - smoothstep(0.25, 0.6, texel))
        * (1. - smoothstep(0.85, 0.97, max(abs(rim.x), abs(rim.y))));
    if strength <= 0. {
        return 1.;
    }
    let q = p + vec3f(n.x, 0., n.z) * 0.15;
    var hidden = 0.;
    var total = 0.;
    for (var k = 0u; k < 8u; k++) {
        let u = vec2f(cos(f32(k) * 0.7853982), sin(f32(k) * 0.7853982));
        let w = max(0., 1. + 2. * dot(u, n.xz));
        var s = 0.;
        for (var r = 0u; r < 2u; r++) {
            let reach = 0.5 + f32(r);
            let tap = q.xz + u * reach;
            let uv = clip(sky.light, vec3f(tap.x, p.y, tap.y)).xy * vec2f(0.5, -0.5) + 0.5;
            if all(uv >= vec2f(0.)) && all(uv < vec2f(1.)) {
                let rise = top - textureLoad(sky_map, vec2i(uv * size), 0) * range - p.y;
                s = max(s, rise * inverseSqrt(rise * rise + reach * reach));
            }
        }
        hidden += w * s * s;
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
fn through_air(p: vec3f, lit: vec3f) -> vec3f {
    let air = scene.air;
    let depth_row = transpose(scene.view.columns)[2].xyz;
    let depth_per_m = length(depth_row);
    // The sine of the view's tilt; the ray rises toward the eye.
    let rise = max(-depth_row.y / depth_per_m, 0.05);
    let above = max(0., p.y - air.x);
    let mist = air.z * air.y / rise * exp(-above / max(air.y, 1e-3));
    let behind = max(0., (clip(scene.view, p).z - scene.scatter.w) / depth_per_m);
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
fn lamp_shadow(p: vec3f, at: vec3f) -> f32 {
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
    let rows = transpose(sky.light.columns);
    let size = vec2f(textureDimensions(sky_map));
    let range = -1. / rows[2].y;
    let top = rows[2].w * range;
    // The map is orthographic, so equal steps on the ground are equal there.
    // A lamp off the map shines unshadowed.
    let from_uv = clip(sky.light, p).xy * vec2f(0.5, -0.5) + 0.5;
    let at_uv = clip(sky.light, at).xy * vec2f(0.5, -0.5) + 0.5;
    if any(at_uv < vec2f(0.)) || any(at_uv >= vec2f(1.)) {
        return 1.;
    }
    // One metre across the ray, on the map.
    let across = vec2f(-way.z, -way.x) * (0.5 * rows[0].x / run);
    // Whether the sky is open above the start of the run being crossed.
    var open = top - textureLoad(sky_map, vec2i(from_uv * size), 0) * range - p.y <= 0.08;
    var dark = 0.;
    // The run of cover being crossed: how dark it is if the sky opens again
    // before the lamp, and if the lamp hangs under it.
    var between = 0.;
    var over_lamp = 0.;
    // Samples sit at set distances from the lamp, so what a ray hits depends
    // on its direction alone and a narrow thing's shadow keeps a clean edge.
    for (var i = min(floor(run / STEP + 0.5), 32.); i > 0.; i -= 1.) {
        let part = 1. - (i - 0.5) * STEP / run;
        let uv = mix(from_uv, at_uv, part);
        let y = p.y + way.y * part;
        let over = top - textureLoad(sky_map, vec2i(uv * size), 0) * range - y;
        if over <= 0.08 {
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
        // How far the ray is from open sky on its nearer side.
        var deep = EAVE;
        for (var s = -1.; s < 2.; s += 2.) {
            var near = 0.;
            var far = deep;
            if top - textureLoad(sky_map, vec2i((uv + across * (s * far)) * size), 0) * range - y > 0.08 {
                continue;
            }
            for (var k = 0; k < 4; k++) {
                let mid = (near + far) * 0.5;
                if top - textureLoad(sky_map, vec2i((uv + across * (s * mid)) * size), 0) * range - y > 0.08 {
                    near = mid;
                } else {
                    far = mid;
                }
            }
            deep = far;
        }
        let solid = smoothstep(0.08, 0.3, over);
        let under = solid * smoothstep(0.5, 1., deep / EAVE);
        var here = solid * min(1., deep / (SIZE * part));
        var last = under * smoothstep(EAVE, EAVE + 0.6, (1. - part) * run);
        if !open {
            let first = smoothstep(EAVE, EAVE + 0.6, part * run);
            here = under * first;
            last *= first;
        }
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
fn rained_on(p: vec3f, n: vec3f) -> f32 {
    if scene.rain.z <= 0. {
        return 1.;
    }
    // How much higher than the face a surface is before it shelters it.
    const CLEAR = 0.15;
    const EDGE = 0.22;
    let slope = -n.xz / max(n.y, 0.5);
    let q = p.xz + n.xz * 0.2;
    let taps = array(vec2f(0.), vec2f(EDGE, 0.), vec2f(-EDGE, 0.), vec2f(0., EDGE), vec2f(0., -EDGE));
    var open = 0.;
    for (var i = 0u; i < 5u; i++) {
        let at = q + taps[i];
        let c = clip(sky.light, leaning(vec3f(at.x, p.y + dot(slope, taps[i]) + CLEAR, at.y)));
        let uv = c.xy * vec2f(0.5, -0.5) + 0.5;
        if any(uv < vec2f(0.)) || any(uv > vec2f(1.)) {
            return 1.;
        }
        open += textureSampleCompareLevel(rain_map, shadow_sampler, uv, c.z);
    }
    return mix(1., open * 0.2, scene.rain.z);
}

// How the ground lies at `p`, from the heights a pace away on each side: how
// low it is among them in metres, then its slope. Heights run on across the
// edges of the terrain's faces, where a face's own normal jumps.
fn lie(p: vec3f) -> vec2f {
    const PACE = 1.2;
    if scene.rain.z <= 0. {
        return vec2f(0.);
    }
    let rows = transpose(sky.light.columns);
    let size = vec2f(textureDimensions(sky_still));
    let ways = array(vec2f(PACE, 0.), vec2f(-PACE, 0.), vec2f(0., PACE), vec2f(0., -PACE));
    var rise = vec4f(0.);
    for (var i = 0u; i < 4u; i++) {
        let at = p.xz + ways[i];
        let uv = clip(sky.light, vec3f(at.x, p.y, at.y)).xy * vec2f(0.5, -0.5) + 0.5;
        if any(uv < vec2f(0.)) || any(uv >= vec2f(1.)) {
            return vec2f(0.);
        }
        let y = (rows[2].w - textureLoad(sky_still, vec2i(uv * size), 0)) / -rows[2].y;
        // A wall beside it is no slope.
        rise[i] = clamp(y - p.y, -0.3, 0.3);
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
    let drop = cell + (floor(clock) % 1024.) * vec2f(0.173, 0.291);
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
fn wetting(p: vec3f, n: vec3f, normal: vec3f, material: u32, bare: f32, footprint: f32) -> Wetting {
    var w = Wetting(1., 1., 0., 0., 200., 0.07, normal, 0., 0.);
    // Rain and wet ground.
    if !effect(256u) || (scene.rain.y <= 0. && scene.rain.x <= 0.) {
        return w;
    }
    let world = p.xz + scene.origin;
    if material == WATER {
        w.rings = rain_rings(world, footprint) * rained_on(p, n);
        return w;
    }
    let open = rained_on(p, n);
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
        let ground = lie(p);
        let dips = 0.65 * noise(world * 0.55) + 0.35 * noise(world * 1.7);
        // Laid stones differ by less than their joints, so water runs over them.
        let hollow = select(clamp(ground.x * 6., -0.4, 0.15), 0., material == STONE);
        let low = dips + hollow - select(0., 0.27, land)
            - 0.6 * smoothstep(0.08, 0.2, ground.y);
        let level = mix(0.95, 0.6, smoothstep(0.35, 1., scene.rain.y));
        w.pool = open * near * smoothstep(0., 0.2, scene.rain.y) * smoothstep(level, level + 0.1, low);
        w.dark *= 1. - 0.55 * w.pool;
        w.sky = mix(w.sky, 0.12, w.pool);
        w.shine = mix(w.shine, 1.2, w.pool);
        w.power = mix(w.power, 300., w.pool);
        w.draw = mix(w.draw, 0.3, w.pool);
        w.normal = normalize(mix(w.normal, vec3f(0., 1., 0.), w.pool));
        w.rings = w.pool * rain_rings(world, footprint);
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
fn lamplight(p: vec3f, n: vec3f, normal: vec3f, glows: bool, wet: Wetting) -> Lamplight {
    const FAINT = 0.02;
    var sum = Lamplight(vec3f(0.), vec3f(0.), vec3f(0.), vec3f(0.));
    // Off, or with none burning, the list is stale.
    if !effect(128u) {
        return sum;
    }
    let spot = (p.xz - lamps.low) / lamps.side;
    if any(spot < vec2f(0.)) || any(spot >= vec2f(f32(LAMP_GRID))) {
        return sum;
    }
    let cell = vec2u(spot);
    let place = cell.y * LAMP_GRID + cell.x;
    let depth_row = transpose(scene.view.columns)[2].xyz;
    let eye = -normalize(depth_row);
    let mist = scene.air.z * exp(-max(0., p.y - scene.air.x) / max(scene.air.y, 1e-3));
    // Start clear of the face's own texel in the height map.
    let from_face = p + n * 0.12;
    for (var i = 0u; i < LAMP_CELL; i++) {
        let index = (lamps.cells[place][i / 16u][i / 4u % 4u] >> (8u * (i % 4u))) & 255u;
        if index == 255u {
            break;
        }
        let lamp = lamps.lights[index];
        let way = lamp.at - p;
        let d2 = dot(way, way);
        let reach2 = lamp.reach * lamp.reach;
        let strongest = max(lamp.light.r, max(lamp.light.g, lamp.light.b));
        // A pane or a flame shows the light it stands by.
        if glows && d2 < 1. {
            sum.own = max(sum.own, lamp.light / strongest * lamp.own * smoothstep(1., 0.6, d2));
        }
        var within = false;
        if lamp.walls > 0u {
            let found = way_out(p, lamp);
            if !found.open {
                continue;
            }
            within = found.within;
        }
        // A window shines out of its wall, and neither lights nor shows in
        // the mist behind it.
        let to_lamp = way * inverseSqrt(max(d2, 1e-4));
        var side = 1.;
        if any(lamp.out != vec3f(0.)) {
            // render::lamps::BEHIND is where this starts.
            side = smoothstep(-0.15, 0.55, -dot(to_lamp, lamp.out));
            if side <= 0. {
                continue;
            }
        }
        // The nearest the view ray above this point passes to the lamp.
        let along = max(0., dot(way, eye));
        let aside = length(way - eye * along);
        let edge = max(0., 1. - aside / (lamp.reach * 0.55));
        let ahead = smoothstep(-0.6, 0.4, dot(way, eye));
        sum.halo += lamp.light * (side * mist * ahead * edge * edge / (0.25 + aside));
        if d2 >= reach2 {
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
            mirrored = max(0., image * glint(wet, to_lamp, eye) - FAINT / strongest);
        }
        // Let light too faint to see fade out before it costs a shadow.
        let seen = max(0., facing * arrives - FAINT / strongest);
        if seen + mirrored <= 0. {
            continue;
        }
        var open = 1.;
        if !within {
            open = lamp_shadow(from_face, lamp.at);
        }
        sum.lit += lamp.light * (seen * open);
        sum.glint += lamp.light * (mirrored * open);
    }
    return sum;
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

@fragment fn shade(s: Surface) -> @location(0) vec4f {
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
    var visibility = 1.;
    // Sun shadows. Off, the shadow pass isn't encoded and its map is stale.
    if effect(1u) && inside && any(key.direct > vec3f(0.)) {
        visibility = shadow_visibility(uv, light.z, n, sun_dir);
    }
    var rgb = s.pigment;
    var normal = n;
    var cavity = 1.;
    var sun = 1.;
    // How much of the surface soaks up rain as bare stone does (wetting).
    var bare = 0.;
    // Mirror finish::GLOW: plain but for the lamp it belongs to.
    const GLOW = 131u;
    let finish = s.finish_flags & 255u;
    let glows = finish == GLOW;
    let material = select(finish, PLAIN, glows);
    // Painted materials: terrain grain and the stroke atlas.
    let painted = effect(2u);
    if (material == GRASS || material == SCREE) && painted {
        let p = s.relative + vec3f(scene.origin.x, 0., scene.origin.y);
        // At regional zoom the small grass patches read as a grid.
        // Fade toward broader, rotated washes. Each grain fades on its own.
        let far = smoothstep(0.12, 0.32, footprint);
        let wash = noise(vec2f(p.x + 0.52*p.z, p.z - 0.52*p.x) * 0.044);
        let meadow = mix(noise(p.xz * 0.24), 0.1 + 0.72 * wash, far * 0.86);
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
            let wet = (151. - 255. * s.pigment.g) / 35.;
            normal = normalize(mix(n, vec3f(0.,1.,0.), smoothstep(0.1, 0.5, wet)));
            let exposure = 1. - normal.y + 0.20*(fleck - 0.5) + 0.13*smoothstep(5.,14.,p.y);
            bare = smoothstep(0.15,0.37,exposure);
            rgb = mix(rgb, stone, bare);
        }
        if windy() {
            // Grass shows its pale side where it bends: in broad fronts as
            // gusts cross it, and in ripples of its own from close by.
            let force = length(scene.wind.xy) / 8.;
            let ripple = wave(p.xz, 2.3, 1300., scene.seconds) * (1. - smoothstep(0.12, 0.4, footprint));
            let bent = force * (gust(p.xz, scene.seconds) + 0.35 * ripple);
            rgb += vec3f(0.13, 0.12, 0.05) * bent * (1. - bare);
        }
    } else if material == WATER {
        // Water surface: ripples, current streaks and foam.
        // The vertex paint carries current and depth, not colour.
        if effect(4u) {
            let surface = water(p, s.current, s.pigment.b, footprint, n);
            rgb = surface.rgb;
            normal = surface.normal;
        } else {
            rgb = still_water(s.pigment.b);
        }
    } else if material != PLAIN && painted {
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
    if material == DIRT || material == STONE || material == TILE || material == ROCK
        || (material == PLAIN && !glows) {
        bare = 1.;
    }
    let wet = wetting(p, n, normal, material, bare, footprint);
    if wet.soak > 1. {
        color = pow(color, vec3f(wet.soak)) * wet.dark;
    }
    let direct = max(0., dot(normal, sun_dir)) * visibility * sun;
    let sky_open = sky_visibility(p, n);
    var indirect = key.ambient * (0.84 + 0.16 * normal.y) * sky_open;
    if effect(8u) {
        indirect += ground_bounce(key, normal, sun_dir);
    }
    let lamp = lamplight(p, n, normal, glows, wet);
    var lit = color * cavity * (indirect + direct * key.direct + lamp.lit) + lamp.own;
    if wet.shine > 0. || wet.rings > 0. {
        // A wet surface mirrors the sky the more the flatter it is seen, and
        // what burns near it. In this view all of a flat face would mirror
        // the sun or the moon at once, so only standing water does.
        let eye = -normalize(transpose(scene.view.columns)[2].xyz);
        let grazing = pow(1. - max(dot(wet.normal, eye), 0.), 5.);
        let sheen = min(wet.sky * (1. + 20. * grazing) + 0.3 * wet.rings, 1.) * sky_open;
        lit += key.ambient * sheen + lamp.glint
            + key.direct * (visibility * wet.pool * glint(wet, sun_dir, eye));
    }
    if effect(16u) {
        lit = through_air(p, lit) + lamp.halo;
    }
    lit *= scene.exposure;
    return vec4f(tone_map(lit), 1.);
}
