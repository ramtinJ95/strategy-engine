// Appended to settlement.wgsl, whose `shade` body becomes `lit_surface`
// (see render::water::shader), so water takes exactly the light, haze and
// exposure of every solid surface before it lets the bed through.

// The solid pass's depth, read-only in the water pass.
@group(1) @binding(0) var bed_depth: texture_depth_multisampled_2d;

// Light lost per metre of water along the view ray: a silty river, where
// a hand's depth shows its bed and an arm's length hides it.
const WATER_EXTINCTION = 2.5;

@fragment fn shade_water(s: Surface) -> @location(0) vec4f {
    let surface = lit_surface(s);
    // Water depth: light from the bed fades with the water it crosses.
    if !effect(32u) {
        return surface;
    }
    // Both projections are orthographic, so clip depth grows linearly
    // along the parallel view rays and its gradient is per metre.
    let bed = textureLoad(bed_depth, vec2i(s.clip.xy), 0);
    let depth_per_m = length(transpose(scene.view.columns)[2].xyz);
    let path = max(bed - s.clip.z, 0.) / depth_per_m;
    // Blended over the solid pass: the bed keeps exp(-k * path).
    return vec4f(surface.rgb, 1. - exp(-WATER_EXTINCTION * path));
}
