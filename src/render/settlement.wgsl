// The solid scene: the vertex stream of every kind of geometry, posed by
// the clock and the wind, and `shade`, which lights it as surface.wgsl does
// every surface.

// A tall thing rooted at `root` bends downwind, the more the higher, and
// swings back and forth at its own time.
fn sway(p: vec3f, root: vec3f) -> vec3f {
    if !windy() {
        return p;
    }
    let high = max(p.y - root.y, 0.);
    let bend = high * high / (high + 4.);
    let own = hash(root.xz * 0.37) + hash(root.zx * 0.21);
    let swing = sin(6.2831853 * (fract(370. * scene.seconds / MOTION_PERIOD) + own));
    let flutter = sin(6.2831853 * (fract(1130. * scene.seconds / MOTION_PERIOD) + own)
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
    let beat = 0.4 * sin(6.2831853 * fract(1010. * scene.seconds / MOTION_PERIOD) + run)
        + 0.25 * sin(6.2831853 * fract(2370. * scene.seconds / MOTION_PERIOD) - 1.9 * run);
    let push = blow * (0.08 + 0.08 * beat);
    // Never longer than it is: far out it also comes up.
    let far = push / sqrt(1. + dot(push, push));
    return p + vec3f(far.x, 1. - sqrt(1. - dot(far, far)), far.y) * drop;
}

// Only trees have an instance-rate stream. The ordinary project entry
// keeps its first_moving convention, including in pages adjacent to trees.
// The overrides come from render::trees::CONSTANTS.
@group(0) @binding(BIND_DIRECTIONS) var<uniform> directions: array<vec4f, DIRECTIONS_PAIRS>;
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

@vertex fn shadow(v: Vertex) -> @builtin(position) vec4f {
    return clip(scene.light, relative(v.world));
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

// A solid kit surface: its paint's alpha carries the finish.
fn solid(p: vec3f, paint: vec4f) -> Surface {
    let finish = u32(round(paint.a*255.));
    return Surface(clip(scene.view, p),p,paint.rgb,vec2f(0.),finish,current(paint, finish));
}

@vertex fn block_shadow(b: Block, @builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return clip(scene.light, block_corner(b, i));
}

@vertex fn block_project(b: Block, @builtin(vertex_index) i: u32) -> Surface {
    return solid(block_corner(b, i), b.paint);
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
    // The height it hangs from, in the same measure.
    @location(11) hangs: vec2f,
}

// Rotate v about the unit axis a by the angle with cosine c and sine s.
fn about(v: vec3f, a: vec3f, c: f32, s: f32) -> vec3f {
    return v * c + cross(a, v) * s + a * dot(a, v) * (1. - c);
}

// The angle a board hanging from a hinge has in the wind: across it, it leans
// and swings; along it, it only rocks.
fn swung(hinge: vec3f, along: vec3f) -> f32 {
    if !windy() {
        return 0.;
    }
    let out = cross(along, vec3f(0., 1., 0.));
    let blow = wind_at(hinge.xz);
    let own = hash(hinge.xz * 0.37);
    let beat = sin(6.2831853 * (fract(610. * scene.seconds / MOTION_PERIOD) + own));
    return clamp(dot(blow, out.xz) * (0.05 + 0.03 * beat) + length(blow) * 0.008 * beat, -0.9, 0.9);
}

// About its hub, by the clock, or by the wind if its phase is below 0.
// Rates are whole turns per wrap of the clock, so the pose never jumps.
// Reduce the angle before the trigonometry, which is only accurate near 0.
fn turned(t: Placed) -> Block {
    let full = 6.2831853;
    var turn = t.spin.w * scene.seconds + t.axle.w;
    if t.axle.w < 0. {
        turn = -swung(t.spin.xyz, t.axle.xyz);
    } else {
        turn -= full * floor(turn / full);
    }
    let c = cos(turn);
    let s = sin(turn);
    let hub = t.spin.xyz;
    let a = t.axle.xyz;
    return Block(hub + about(t.center - hub, a, c, s), t.paint,
                 about(t.x, a, c, s), about(t.y, a, c, s), about(t.z, a, c, s));
}

fn part_corner(b: Block, v: PartCorner) -> vec3f {
    let p = b.center + b.x * v.anchor.x + b.y * v.anchor.y + b.z * v.anchor.z
        + normalize(b.x) * v.offset.x + normalize(b.y) * v.offset.y + normalize(b.z) * v.offset.z;
    let drop = length(b.y) * (v.hangs.x - v.anchor.y) + v.hangs.y - v.offset.y;
    return relative(hung(p, drop));
}

@vertex fn part_shadow(t: Placed, v: PartCorner) -> @builtin(position) vec4f {
    return clip(scene.light, part_corner(turned(t), v));
}

@vertex fn part_project(t: Placed, v: PartCorner) -> Surface {
    let b = turned(t);
    let p = part_corner(b, v);
    let slot = u32(round(v.paint.a * 255.));
    var paint = v.paint;
    if slot == PLACED_SLOT {
        paint = b.paint;
    } else if slot == WALL_SLOT {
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
    if b.paint.a >= f32(CAP_TAG) / 255. {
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
    if (finish & (TUNIC_TAG | CAP_TAG)) != 0u {
        let dye = outfit >> select(0u, 15u, (finish & CAP_TAG) != 0u);
        rgb = vec3f(vec3u(dye, dye >> 5u, dye >> 10u) & vec3u(31u)) / 31.;
    }
    // Expanded ABC / ACD faces use the same local 16 px/m mapping as doors.
    let quad = array(vec2f(0,0), vec2f(1,0), vec2f(1,1),
                     vec2f(0,0), vec2f(1,1), vec2f(0,1))[index % 6u];
    return Surface(clip(scene.view, p), p, rgb, quad, (finish & ~(TUNIC_TAG | CAP_TAG)) | MOVING_FLAG, vec2f(0.));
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

@fragment fn shade(s: Surface) -> @location(0) vec4f {
    return lit_surface(s);
}
