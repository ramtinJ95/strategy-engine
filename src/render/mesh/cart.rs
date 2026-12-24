//! A towed vehicle is kit parts plus the same load recipes a carrier
//! wears, packed into its bed. Measured in metres from the middle of the axle.
use super::villager::Rig;
use super::{BodyVertex, Load, Rigid, Vec3};
use crate::kit::vehicles::{VEHICLES, Vehicle};
use crate::kit::villagers::{Beam, Kind, Part, Recipe, Swatch, VILLAGERS};
use std::ops::Range;

const fn slat(from: [f32; 3], to: [f32; 3], size: [f32; 2]) -> Beam {
    Beam {
        from,
        to,
        size,
        paint: Swatch::Plain([226, 194, 140]),
    }
}

/// Pale splinters, in metres, whatever it is that was hit.
const GASH: [Beam; 4] = [
    slat([-0.4, -0.6, 0.], [0.34, 0.66, 0.08], [0.26, 0.16]),
    slat([0.4, -0.66, 0.], [-0.24, 0.44, 0.14], [0.22, 0.14]),
    slat([0.04, -0.2, -0.05], [0.24, 0.1, 0.6], [0.18, 0.16]),
    slat([-0.24, 0.16, -0.05], [-0.44, 0.4, 0.5], [0.16, 0.16]),
];

impl Rigid {
    /// One run per vehicle and load, vehicle-major, then each load on the
    /// ground and each kind of body lying there, appended to the shared
    /// template buffer.
    pub(in crate::render) fn templates(vertices: &mut Vec<BodyVertex>) -> Vec<Range<u32>> {
        let mut ranges = Vec::with_capacity(VEHICLES.len() * Load::count());
        for vehicle in VEHICLES.iter() {
            let body = body(vehicle);
            let loads = std::iter::once(None).chain(VILLAGERS.recipes().map(Some));
            for load in loads {
                let start = vertices.len() as u32;
                vertices.extend_from_slice(&body);
                if let Some((_, recipe)) = load {
                    vertices.extend(packed(vehicle, recipe).expect("checked at kit load"));
                }
                ranges.push(start..vertices.len() as u32);
            }
        }
        let loads = VILLAGERS.recipes().map(|(_, recipe)| Rig::dropped(recipe));
        let still = std::iter::once(Vec::new())
            .chain(loads)
            .chain(Kind::all().map(Rig::lying));
        let still = still.chain([GASH
            .iter()
            .fold(Rig::default(), |mut rig, slat| {
                rig.shape(Vec3::ZERO, &Part::Beam(*slat), 1.);
                rig
            })
            .vertices]);
        for thing in still {
            let start = vertices.len() as u32;
            vertices.extend(thing);
            ranges.push(start..vertices.len() as u32);
        }
        ranges
    }

    /// The run of a load by itself on the ground.
    pub(in crate::render) fn dropped(load: Load) -> Load {
        Load(VEHICLES.len() * Load::count() + load.0)
    }

    /// The run of a body that lies on the ground.
    pub(in crate::render) fn lying(kind: Kind) -> Load {
        Load((VEHICLES.len() + 1) * Load::count() + kind.index())
    }

    /// The run of a fresh break in the face of something, looking to +Z.
    pub(in crate::render) fn gash() -> Load {
        Load((VEHICLES.len() + 1) * Load::count() + Kind::all().count())
    }

    pub(in crate::render) fn runs() -> usize {
        Self::gash().0 + 1
    }
}

/// Refuse a vehicle whose bed cannot hold a load. Return the farthest any
/// of its vertices can reach from the puller, and the farthest on the ground.
pub(crate) fn measure_vehicle(name: &str, vehicle: &Vehicle) -> Result<(f32, f64, f64), String> {
    let vertices = built(name, vehicle)?;
    let far = vertices.iter().map(distance).fold(0., f32::max);
    let grip = glam::Vec2::new(0., vehicle.hitch as f32);
    let ground = (vertices.iter())
        .map(|v| glam::Vec2::new(v.vertex.position[0], v.vertex.position[2]).distance(grip))
        .fold(0., f32::max);
    // The axle is a hitch from the puller's centre, half a body above ground.
    let reach = vehicle.hitch as f32 + crate::traffic::BODY.y as f32 * 0.5 + far;
    let across = (vertices.iter())
        .map(|v| v.vertex.position[0].abs())
        .fold(0., f32::max);
    Ok((reach, f64::from(ground), f64::from(across)))
}

// The body with every load it can carry.
fn built(name: &str, vehicle: &Vehicle) -> Result<Vec<BodyVertex>, String> {
    let mut vertices = body(vehicle);
    for (good, recipe) in VILLAGERS.recipes() {
        vertices.extend(packed(vehicle, recipe).map_err(|e| format!("{name}: {good} {e}"))?);
    }
    Ok(vertices)
}

/// The corners of the ground rectangle under a built vehicle, across and
/// along it from the middle of its axle.
#[cfg(test)]
pub(crate) fn footprint(vehicle: &Vehicle) -> [glam::Vec2; 2] {
    let xz = |v: &BodyVertex| glam::Vec2::new(v.vertex.position[0], v.vertex.position[2]);
    let built = built("", vehicle).unwrap();
    let low = built
        .iter()
        .map(xz)
        .fold(glam::Vec2::INFINITY, glam::Vec2::min);
    [
        low,
        built
            .iter()
            .map(xz)
            .fold(-glam::Vec2::INFINITY, glam::Vec2::max),
    ]
}

fn distance(v: &BodyVertex) -> f32 {
    Vec3::from(v.vertex.position).length()
}

fn body(vehicle: &Vehicle) -> Vec<BodyVertex> {
    let mut rig = Rig::default();
    for part in &vehicle.parts {
        rig.shape(Vec3::ZERO, part, 1.);
    }
    rig.vertices
}

// Copies fill the bed row by row, then layer by layer, centred on it.
fn packed(vehicle: &Vehicle, recipe: &Recipe) -> Result<Vec<BodyVertex>, String> {
    let mut rig = Rig::default();
    rig.parts(&recipe.parts, 1.);
    // Recipes are authored on the carrier's body. A lying load tips back.
    let body = crate::traffic::BODY.as_vec3();
    let mut bundle = rig.vertices;
    for v in &mut bundle {
        let p = Vec3::from(v.vertex.position) * body;
        let p = if recipe.lie {
            Vec3::new(p.x, p.z, -p.y)
        } else {
            p
        };
        v.vertex.position = p.to_array();
    }
    let (lo, hi) = bundle
        .iter()
        .fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), v| {
            let p = Vec3::from(v.vertex.position);
            (lo.min(p), hi.max(p))
        });
    let size = hi - lo;
    let bed = &vehicle.bed;
    let [cols, rows] = [(bed.size[0], size.x), (bed.size[1], size.z)]
        .map(|(room, need)| (room / need).floor() as u32);
    if cols == 0 || rows == 0 {
        return Err(format!(
            "is {:.2} by {:.2} m in the bed, which is {:.2} by {:.2} m",
            size.x, size.z, bed.size[0], bed.size[1]
        ));
    }
    let floor = Vec3::from(bed.at);
    let mut out = Vec::with_capacity(bundle.len() * usize::from(bed.most));
    for i in 0..u32::from(bed.most) {
        let (layer, slot) = (i / (cols * rows), i % (cols * rows));
        let cell = Vec3::new(
            (slot % cols) as f32 + 0.5 - cols as f32 * 0.5,
            layer as f32,
            (slot / cols) as f32 + 0.5 - rows as f32 * 0.5,
        );
        let base = Vec3::new((lo.x + hi.x) * 0.5, lo.y, (lo.z + hi.z) * 0.5);
        let offset = floor + cell * size - base;
        out.extend(bundle.iter().map(|v| {
            let mut v = *v;
            v.vertex.position = (Vec3::from(v.vertex.position) + offset).to_array();
            v
        }));
    }
    Ok(out)
}
