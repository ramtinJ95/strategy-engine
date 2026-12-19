# Game and engine concepts

Use this as a working reference, not a feature backlog. Start with a player-visible question, pick a comparison, then search the terms below for techniques that might explain the result. For each experiment, record what changed, what stayed fixed and what would make us reject the change.

[Game direction](design.md) · [Running and testing the engine](testing.md)

## Find a topic

- [Player decisions](#player-decisions)
- [Teaching and interface](#teaching-and-interface)
- [Input and response](#input-and-response)
- [Motion and feedback](#motion-and-feedback)
- [Simulation and tests](#simulation-and-tests)
- [Frame time and scale](#frame-time-and-scale)
- [Colour and lighting](#colour-and-lighting)
- [Shadows and reflections](#shadows-and-reflections)
- [Materials and surfaces](#materials-and-surfaces)
- [Camera and image stability](#camera-and-image-stability)
- [Geometry and nature](#geometry-and-nature)
- [Sky and water](#sky-and-water)
- [Audio](#audio)
- [Networking if needed](#networking-if-needed)
- [Production and review](#production-and-review)

## Player decisions

**Can a player explain why the mill stopped after the siege?**

### A day and a campaign

A harvest, a levy and a winter should connect. Ask what changed tomorrow because of a decision tonight.

Terms: Core loop · Meta loop · Flow · Daily rhythm / day-night routines · Replayability

### Unscripted outcomes

Give two players the same river crossing. Do they find different viable layouts, or is one obviously superior?

Terms: Emergence · Systemic design · Risk vs reward · Meaningful choice · Player agency · Player expression · Sandbox / toybox

### Learning and pressure

Compare a novice and a returning player. Separate learning from rising threat. Quietly weakening a horde can undermine the value of scouting.

Terms: Variable reward · Intrinsic vs extrinsic motivation · Mastery curve · Difficulty curve / pacing · Rubber-banding (difficulty)

### A town worth visiting

Watch where a visitor looks without markers. A mill wheel can guide them to an interesting place, even with no collectible or reward.

Terms: Discoverability / secrets · Environmental storytelling · Ambient life · Points of interest density · Weenies / landmarks (navigation magnets) · Social presence · Collections / completionism · Photo mode

## Teaching and interface

**Can someone place a workshop and trace a failed delivery without instructions?**

### First use

A door affords entry; a doorstep and preview path signal that fact. Let the first successful placement teach the next.

Terms: Affordance · Signifiers · Golden path · Breadcrumbing · Onboarding / first-time user experience (FTUE) · Teach by doing · Diegetic UI

### Finding the cause

Group related facts. Start at the hungry household and follow the missing meal to the interrupted route.

Terms: Progressive disclosure · Information scent · Visual hierarchy · Gestalt principles · Recognition over recall · Consistency / standards · Mental model

### Choosing and navigating

A tiny distant target costs pointer travel and many choices cost decision time. Repeat the command with a controller and check where focus returns.

Terms: Fitts's law · Hick's law · Wayfinding · Minimap / compass · Waypoints / markers · Contextual prompts · Focus states / controller navigation

### Access

Try long labels, muted audio and reduced motion. Verify a closed gate is recognisable without relying on red versus green.

Terms: Readable text at distance (legibility) · Safe area / overscan · Accessibility (remapping, subtitles, colour-blind modes, motion comfort) · Localization

## Input and response

**When the cursor crosses the river, what follows it immediately and what waits for a valid result?**

### Intent

Test small stick movements, snapping and quick reversals. A buffered click must not place a second building after cancelling.

Terms: Input buffering · Aim assist / magnetism · Input dead zones / response curves · Turn rate / sensitivity curves · Momentum preservation

### Time to feedback

Draw the footprint immediately; mark unverified routes as provisional. Coalesce expensive work without dropping the final pointer position. Measure display delay separately from command time.

Terms: Perceived latency · Optimistic UI · Instant feedback · Debounce / throttle · Input-to-photon latency

### Loading

Approach an uncached district at full zoom speed. Keep input alive and never let a missing model imply an occupied plot is free.

Terms: Graceful degradation · Progressive enhancement · Skeleton screens / placeholders · Prefetching · Loading masking (corridors, elevators, fades)

## Motion and feedback

**Can a person read a charge, a heavy impact and a retreat at settlement scale?**

### Camera response

Replay start, stop, reverse and zoom at several frame rates. Compare time to settle, overshoot and whether the point of interest drifts.

Terms: Camera lead / look-ahead · Camera damping / smoothing · Acceleration curves · Deceleration / friction curves · Easing curves

### Contact and interruption

Make the wind-up readable without slowing the whole simulation when one unit strikes. Check interruption before and after the impact frame.

Terms: Hitstop · Impact frame · Screen shake / trauma · Animation cancelling · Animation principles (anticipation, follow-through, overshoot) · Squash and stretch · Readability / telegraphing · Weight / heft

### Layers

Compare a gate breach with each feedback channel muted in turn. Offer a motion-comfort alternative.

Terms: Juice · Feedback layering (sound + visual + haptic) · Haptics / rumble · Adaptive triggers

### Walking on terrain

Inspect steps, turns and slopes at half speed. Check that the animation follows the same navigable surface and speed as the simulation.

Terms: Step-up / step offset · Slope handling · Root motion · Motion matching · Inverse kinematics (IK) / foot planting · Procedural animation · Ragdoll / active ragdoll

### If direct character control appears

Late and early jump forgiveness solve different timing errors. Do not add platformer rules to autonomous villagers without a concrete need.

Terms: Coyote time · Jump buffering · Air control · Variable jump height · Apex hang / gravity modulation · Fast fall · Corner correction · Ledge forgiveness

## Simulation and tests

**A route must exist before a claim about every segment can mean anything.**

### Progress

Send opposing carts through a gate. Distinguish mutual waiting, repeated yielding without progress, and one cart never getting a turn.

Terms: Systems correctness · Liveness · Deadlock freedom · Livelock · Starvation

### Concurrent work

Define who can see what and when. A stale background result must not replace a more recent layout. Real-time operation order and valid transaction order are different guarantees.

Terms: Race conditions · Linearizability · Serializability · Eventual consistency

### Edits

Reject a bad replacement without losing the old site. Check that applying the same valid replacement twice gives the same layout. Assert a nonempty route before testing clearance.

Terms: Idempotency · Atomicity · Invariants · Vacuously true

### Replay

Record input order, seed and build. Separate simulation ticks from drawing. Recheck near the coordinate limit before promising cross-machine equality.

Terms: Determinism · Fixed timestep · Floating-point determinism · Large-world coordinates / origin rebasing

### Regression evidence

Generate obstructed layouts, reduce failures to a short trace, and pair a reviewed image with a geometric assertion. Never bless a changed reference sight unseen.

Terms: Fuzzing · Property-based testing · Golden / snapshot tests · Regression gates

## Frame time and scale

**Why does panning into a busy market hitch when the average frame rate seems fine?**

### Measurement

Record cold and warm runs, hardware, scene, resolution and frame-time distribution. A long tail matters. CPU submission time alone does not measure GPU completion.

Terms: Frame budget · Frame pacing · Percentile frame times (p99 / 1 % lows) · Hitches / stutter · CPU-bound vs GPU-bound · Bandwidth-bound / fill-rate-bound · Profiling / GPU timers · Thermal throttling

### Submission

Hold the camera fixed and duplicate roofs. Compare submission cost and state churn before choosing a draw strategy.

Terms: Draw calls · State changes · Instancing / batching · GPU-driven rendering · Indirect draws

### Visibility

Zoom out over walls and trees. Count visible work and watch silhouettes for popping or missing objects.

Terms: LOD (level of detail) · HLOD · Impostors · Culling (frustum, occlusion, distance, small-object) · Hierarchical Z-buffer (HZB)

### Residency and shaders

Visit a district twice. Separate first-use compilation, upload stalls and steady-state shader cost.

Terms: Streaming · Asset compression (texture, mesh) · Shader precompilation / pipeline cache · Shader permutations · Register pressure / occupancy

### Work scheduling

Trace route rebuilds during a drag. Avoid recalculating unchanged paths; only then compare scheduling options and watch for stale results.

Terms: Async compute · Time slicing / amortization · Job system / multithreading · Data-oriented design / cache locality · Memory pools / allocation-free frames

### Pixel cost

Halve resolution at a fixed view. Compare the time change and the readability of thin paths and text.

Terms: Dynamic resolution / upscaling · Variable rate shading (VRS) · Overdraw

## Colour and lighting

**Can a viewer recognise the same building in sun, torchlight and shade?**

### Light and output

Light and blend in linear space. Check for a second display conversion, crushed dark paths and clipped plaster before changing textures.

Terms: PBR (physically based rendering) · Linear colour space · HDR rendering · Physically based sun and sky intensity · Tone mapping (ACES / AgX) · Exposure / eye adaptation · Colour grading / LUT · White balance

### Sources

Move a torch past the gate. A bright flame in the image does not by itself light the wall.

Terms: Light probes / reflection probes · Image-based lighting (IBL) · Area lights · Photometric lights / IES profiles · Light clustering / tiled lighting · Emissive surfaces

### Indirect light alternatives

Start with ambient fill. Compare a shaded alley with a sunlit yard before investing in bounced light.

Terms: Global illumination (GI) · Multi-bounce GI · Radiance cache / irradiance cache · DDGI (dynamic diffuse GI probes) · Surfels · Voxel GI · Screen-space GI (SSGI)

### Advanced sampling

For a reference renderer, compare noise and bias at equal time. These are research options, not prerequisites for a readable town.

Terms: Path tracing · Ray tracing (hardware ray queries) · BVH / BLAS / TLAS · ReSTIR (DI / GI) · Importance sampling · Next-event estimation · Russian roulette

## Shadows and reflections

**Do buildings feel grounded and can players still see the road behind a tower?**

### Cast shadows

Rotate over a roof edge and a low wall. Look for stripes, detached shadows and resolution changes.

Terms: Shadow maps · Cascaded shadow maps · Virtual shadow maps · Ray-traced shadows · PCF / PCSS soft shadows · Shadow bias / acne / peter-panning

### Contact and occlusion

Check the foot of a wall and a walking villager. Avoid dark halos around silhouettes.

Terms: Contact shadows · Ambient occlusion (SSAO / GTAO / RTAO) · Specular occlusion · Bent normals · Capsule shadows (characters)

### Reflections

Pan the bridge out of frame while keeping its reflection in view. Screen-space information disappears; compare a fallback or simpler water.

Terms: Screen-space reflections (SSR) · Ray-traced reflections · Planar reflections · Reflection probes / box projection · Glossy reflections · Hybrid reflections (screen-space + ray traced + probe fallback)

## Materials and surfaces

**What tells a player that a lane is dirt, a roof is tile and a path has iced over?**

### Base response

Rotate a wet stone through grazing angles. Check highlight shape against dry stone and metal.

Terms: BRDF · GGX / microfacet model · Multi-scatter / energy compensation · Fresnel · Roughness / metalness workflow

### Special surfaces

Use only when the material distinction survives normal play distance. Test cloth, leaves and glass separately.

Terms: Clear coat · Sheen · Anisotropy · Subsurface scattering (SSS) · Translucency / transmission · Thin-film interference

### Relief and scale

Inspect a wall close up and from above. Normal changes cannot fix a missing silhouette.

Terms: Normal mapping · Parallax occlusion mapping (POM) · Displacement / tessellation · Detail maps · Texel density

### Breaking repetition

Follow the same surface around a corner and across two plots. Look for seams and visibly repeated stamps.

Terms: Triplanar mapping · Texture bombing / anti-tiling · Decals · Virtual texturing · Scanned / photogrammetry materials · Material layering / blending

### Time and weather

Compare the same doorstep after wear, rainfall and snow. The usable entrance should remain visible.

Terms: Weathering / wear masks · Wetness / puddles · Snow / dust accumulation

## Camera and image stability

**Can a player track a narrow path through camera movement?**

### Lens choices

Compare against a clean frame. Keep effects that help depth or mood without hiding a lane, unit or selection edge.

Terms: Physical camera (aperture, shutter, ISO) · Depth of field / bokeh · Motion blur · Bloom / glare · Lens flare · Chromatic aberration · Vignetting · Film grain / sensor noise · Lens distortion · Halation

### Edges over time

Inspect a moving shot, not just stills. Look behind a tower as the road reappears. Compare edge crawl, stale pixels and trails.

Terms: Image stability · TAA (temporal anti-aliasing) · TAAU / temporal upscaling · MSAA / FXAA / SMAA · Ghosting · Disocclusion · Motion vectors · Denoising (SVGF / a-trous) · Temporal stability / flicker

### Fine detail

Pan diagonally over roof tiles and cobbles at a shallow angle. Distinguish texture shimmer from moving highlights.

Terms: Specular aliasing · Mip mapping · Anisotropic filtering · Blue noise / dithering

## Geometry and nature

**Does procedural variation respect the authored footprint?**

### Shapes

Read a roofline at the smallest useful size. Prefer silhouette changes to detail that vanishes at that distance.

Terms: Virtualized geometry / meshlets · Mesh shaders · Silhouette detail · Bevelled edges / edge wear

### Cutouts and layers

Overlap tree crowns against a light road. Check order, edge sparkle and apparent density.

Terms: Alpha to coverage · Alpha testing vs alpha blending · Order-independent transparency

### Characters

Check a cloak on stairs and a helmet turning. Decide whether detail is visible from the command camera.

Terms: Hair and fur strands · Cloth simulation · Skinning / blend shapes

### Vegetation

Repeat a seed, move a building and inspect nearby props. No new tree or barrel may block the only doorway.

Terms: Foliage translucency · Wind animation (trunk, branch, leaf) · Grass blades · Procedural scattering · Biome / ecotope rules · Tree growth models (space colonization, L-systems) · Leaf litter

### Ground

Trace a route over a slope to the river. Reject floating foundations and ensure visible drainage agrees with the terrain.

Terms: Terrain blending (objects into ground) · Erosion / hydrology

## Sky and water

**Can weather signal danger without obscuring it?**

### Distance and weather

Compare the same treeline in clear weather and fog. Preserve actionable silhouettes and distinguish atmosphere from hidden map information.

Terms: Physically based sky / atmospheric scattering · Aerial perspective · Volumetric fog / froxels · God rays / light shafts · Volumetric clouds · Participating media · Height fog · Rain / rain streaks / splashes

### River surface

Watch where a pier meets moving water. Start with shoreline cues; an ocean model needs a reason in a river valley.

Terms: Caustics · FFT ocean · Foam / whitecaps · Shoreline wetness · Underwater scattering / absorption · Refraction

## Audio

**Can a player locate a breach without seeing it and still play if audio is muted?**

### Space

Move the listener past a tower while a bell rings. Check direction, obstruction and abrupt acoustic changes.

Terms: Spatial audio / HRTF · Occlusion / obstruction · Reverb zones / convolution reverb · Doppler effect

### Mix

Stress a busy market during an alarm. Preserve directional urgency, avoid repeated samples and pair critical alerts with visuals.

Terms: Ambience beds · Randomized variation (pitch, volume) · Audio LOD · Adaptive / dynamic music · Sound priority / voice limiting

## Networking if needed

**Parallel isolated engine processes do not need a multiplayer protocol.**

### Authority

If shared play is proposed, specify who owns an order, when it becomes final and which predictions can be revised.

Terms: Client-side prediction · Server reconciliation · Rubber-banding (network) · Lag compensation / rewind · Rollback netcode · Authoritative server · Cheat resistance

### Transport and timing

Replay delayed and reordered traffic. Measure visible correction, missing updates and bytes per second before choosing a scheme.

Terms: Entity interpolation · Extrapolation / dead reckoning · Tick rate · Snapshot compression / delta encoding · Interest management / relevancy · Jitter buffer · Clock synchronization · Bandwidth budget

## Production and review

**What evidence would change our mind?**

### Look and feel

Hold layout, lens and time constant. Change one thing, hide the variant names and ask which route a person would take.

Terms: A/B captures · Blind review · Reference matching (photo targets) · Look development · Playtesting

### Finding failures

Keep a minimal failing command stream, build revision and environment. Compare captures, locate the first bad revision and turn the failure into a repeatable check.

Terms: Kill switches / feature flags · Telemetry / heatmaps · Crash reporting · Bisecting regressions · Visual regression testing
