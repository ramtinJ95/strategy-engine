// Appended to settlement.wgsl, whose `shade` body becomes `lit_surface`
// (see render::water::shader), so water takes exactly the light, haze and
// exposure of every solid surface before it lets the bed through.

// The solid pass's depth, read-only in the water pass.
@group(1) @binding(0) var bed_depth: texture_depth_multisampled_2d;

// Light lost per metre of water along the view ray: a silty river, where
// a hand's depth shows its bed and an arm's length hides it.
const WATER_EXTINCTION = 2.5;

// The standard positions of render::SAMPLES = 4, from the pixel centre.
const SAMPLE_OFFSETS = array(vec2f(-0.125, -0.375), vec2f(0.375, -0.125),
                             vec2f(-0.375, 0.125), vec2f(0.125, 0.375));

@fragment fn shade_water(s: Surface, @builtin(sample_mask) covered: u32) -> @location(0) vec4f {
    let surface = lit_surface(s);
    let slope = vec2f(dpdx(s.clip.z), dpdy(s.clip.z));
    // Water depth: light from the bed fades with the water it crosses.
    if !effect(32u) {
        return surface;
    }
    // Both projections are orthographic, so clip depth grows linearly
    // along the parallel view rays and its gradient is per metre.
    let depth_per_m = length(transpose(scene.view.columns)[2].xyz);
    let pixel = vec2i(s.clip.xy);
    // One colour is written to every sample this face covers in front of
    // the bed, so average what each of them lets through. At a waterline
    // a single sample can belong to the bank.
    var seen = 0.;
    var written = 0.;
    for (var i = 0; i < 4; i++) {
        let water = s.clip.z + dot(slope, SAMPLE_OFFSETS[i]);
        let bed = textureLoad(bed_depth, pixel, i);
        if (covered & (1u << u32(i))) != 0u && water < bed {
            seen += exp(-WATER_EXTINCTION * (bed - water) / depth_per_m);
            written += 1.;
        }
    }
    // Blended over the solid pass: the bed keeps what the water lets through.
    return vec4f(surface.rgb, 1. - seen / max(written, 1.));
}
