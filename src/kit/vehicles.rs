//! Towed rigid bodies, named. Each is parts in metres: the origin is the
//! middle of the axle on the ground, +Z points along the shafts to the
//! puller. A crew with cargo tows the vehicle its road kind names.
use super::villagers::{Arms, Part, Recipe, VILLAGERS, check_parts};
use super::{Deserialize, LazyLock};
use crate::basis::{BODY, Ribbon};
use glam::{DVec3, Vec2, Vec3};
use std::{collections::BTreeMap, f32::consts::TAU};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Vehicle {
    /// The road kind it is towed on.
    pub road: Ribbon,
    /// Straight-line distance from the axle to the puller's grip.
    pub hitch: f64,
    /// The villager hold that grips the shafts.
    pub hold: String,
    pub parts: Vec<Part>,
    pub bed: Bed,
    /// Farthest any vertex reaches from the grip, measured from the built
    /// body and every packed load at kit load.
    #[serde(skip)]
    pub reach: f32,
    /// Farthest any vertex reaches from the puller on the ground, measured
    /// the same way.
    #[serde(skip)]
    pub radius: f64,
    /// Farthest any vertex reaches across the axle, measured the same way.
    #[serde(skip)]
    pub half_width: f64,
}

/// Loads are packed in rows and layers on the bed, never past its edges.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Bed {
    /// Centre of the bed floor.
    pub at: [f32; 3],
    /// Inner width and length.
    pub size: [f32; 2],
    /// The most copies of one load the bed holds.
    pub most: u8,
}

/// Keyed by name. The key order is the template order.
pub(crate) struct Vehicles(pub BTreeMap<String, Vehicle>);

pub(crate) static VEHICLES: LazyLock<Vehicles> = LazyLock::new(|| {
    Vehicles::parse(include_str!("../../assets/vehicles.json"))
        .unwrap_or_else(|e| panic!("assets/vehicles.json: {e}"))
});

impl Vehicles {
    pub(crate) fn parse(json: &str) -> Result<Self, String> {
        let list: BTreeMap<String, Vehicle> =
            serde_json::from_str(json).map_err(|e| e.to_string())?;
        let mut roads = Vec::new();
        let list = list
            .into_iter()
            .map(|(name, mut v)| {
                check_parts(&name, &v.parts)?;
                VILLAGERS.check_arms(&name, &Arms::Hold(v.hold.clone()))?;
                if !(v.hitch > 0. && v.bed.most > 0 && v.bed.size.iter().all(|s| *s > 0.)) {
                    return Err(format!(
                        "{name} needs a hitch and a bed that holds something"
                    ));
                }
                if roads.contains(&v.road) {
                    return Err(format!("{name} shares its road kind with another vehicle"));
                }
                roads.push(v.road);
                (v.reach, v.radius, v.half_width) = measure(&name, &v)?;
                Ok((name, v))
            })
            .collect::<Result<_, String>>()?;
        Ok(Self(list))
    }

    /// The vehicle towed on this road kind, and its template index.
    pub(crate) fn on(&self, road: Ribbon) -> Option<(usize, &Vehicle)> {
        self.0.values().enumerate().find(|(_, v)| v.road == road)
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &Vehicle> {
        self.0.values()
    }
}

/// Reach from the grip, radius on the ground about the grip and half width
/// of the built body with every load packed on its bed.
fn measure(name: &str, vehicle: &Vehicle) -> Result<(f32, f64, f64), String> {
    let mut points = Corners::default();
    for part in &vehicle.parts {
        points.part(Vec3::ZERO, part);
    }
    let mut points = points.0;
    for (good, recipe) in VILLAGERS.recipes() {
        points.extend(packed(vehicle, recipe).map_err(|e| format!("{name}: {good} {e}"))?);
    }
    let far = points.iter().map(|p| p.length()).fold(0., f32::max);
    let grip = Vec2::new(0., vehicle.hitch as f32);
    let ground = (points.iter())
        .map(|p| Vec2::new(p.x, p.z).distance(grip))
        .fold(0., f32::max);
    // The axle is a hitch from the puller's centre, half a body above ground.
    let reach = vehicle.hitch as f32 + BODY.y as f32 * 0.5 + far;
    let across = points.iter().map(|p| p.x.abs()).fold(0., f32::max);
    Ok((reach, f64::from(ground), f64::from(across)))
}

// Copies fill the bed row by row, then layer by layer, centred on it.
fn packed(vehicle: &Vehicle, recipe: &Recipe) -> Result<Vec<Vec3>, String> {
    let mut load = Corners::default();
    load.carried(&recipe.parts);
    // Recipes are authored on the carrier's body. A lying load tips back.
    let body = BODY.as_vec3();
    let bundle: Vec<Vec3> = (load.0.into_iter())
        .map(|p| {
            let p = p * body;
            if recipe.lie {
                Vec3::new(p.x, p.z, -p.y)
            } else {
                p
            }
        })
        .collect();
    let (lo, hi) = (bundle.iter()).fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), p| {
        (lo.min(*p), hi.max(*p))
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
    let base = Vec3::new((lo.x + hi.x) * 0.5, lo.y, (lo.z + hi.z) * 0.5);
    let mut out = Vec::with_capacity(bundle.len() * usize::from(bed.most));
    for i in 0..u32::from(bed.most) {
        let (layer, slot) = (i / (cols * rows), i % (cols * rows));
        let cell = Vec3::new(
            (slot % cols) as f32 + 0.5 - cols as f32 * 0.5,
            layer as f32,
            (slot / cols) as f32 + 0.5 - rows as f32 * 0.5,
        );
        let offset = floor + cell * size - base;
        out.extend(bundle.iter().map(|p| *p + offset));
    }
    Ok(out)
}

/// The corners of parts, summed in the order the mesh builder sums them so
/// a measure matches the drawn body to the bit.
#[derive(Default)]
struct Corners(Vec<Vec3>);

impl Corners {
    // Load parts: blocks hang from the torso, other shapes stand on the
    // ground.
    fn carried(&mut self, parts: &[Part]) {
        for part in parts {
            if let Part::Block(b) = part {
                let at = (DVec3::new(0., 0.51, 0.) + DVec3::from(b.at)).as_vec3();
                let [x, y, z] = b.size;
                self.block(
                    at - Vec3::Y * 0.5,
                    Vec3::X * (x * 0.5),
                    Vec3::Y * (y * 0.5),
                    Vec3::Z * (z * 0.5),
                );
            } else {
                self.part(-0.5 * Vec3::Y, part);
            }
        }
    }

    fn part(&mut self, origin: Vec3, part: &Part) {
        match part {
            Part::Block(b) => {
                let at = Vec3::new(b.at[0] as f32, b.at[1] as f32, b.at[2] as f32);
                let half = Vec3::from(b.size) * 0.5;
                self.block(
                    origin + at,
                    Vec3::X * half.x,
                    Vec3::Y * half.y,
                    Vec3::Z * half.z,
                );
            }
            Part::Turned(t) => {
                for &[x, y, z, w, d] in &t.rings {
                    self.0
                        .extend(RING.map(|(u, v)| origin + Vec3::new(x + u * w, y, z + v * d)));
                }
            }
            Part::Beam(b) => {
                let [from, to] = [b.from, b.to].map(Vec3::from);
                let [w, d] = b.size;
                let half = (to - from) * 0.5;
                let x = Vec3::Y.cross(half).try_normalize().unwrap_or(Vec3::X) * (w * 0.5);
                let y = half.cross(x).normalize() * (d * 0.5);
                self.block(origin + from + half, x, y, half);
            }
            Part::Wheel(w) => self.wheel(
                origin + Vec3::from(w.hub),
                w.hub[1],
                w.width,
                w.rim,
                w.spokes,
            ),
        }
    }

    // Rim segments, spokes and a boss, in the plane across the X axis.
    fn wheel(&mut self, hub: Vec3, radius: f32, width: f32, rim: f32, spokes: u8) {
        let x = Vec3::X * (width * 0.5);
        let ray = |turn: f32| {
            let (sin, cos) = (TAU * turn).sin_cos();
            (Vec3::new(0., cos, sin), Vec3::new(0., -sin, cos))
        };
        let segments = 2 * u32::from(spokes);
        let chord = TAU * radius / segments as f32;
        for i in 0..segments {
            let (out, along) = ray((i as f32 + 0.5) / segments as f32);
            let center = hub + out * (radius - rim * 0.5);
            self.block(center, x, out * (rim * 0.5), along * (chord * 0.55));
        }
        let spoke = radius - rim;
        for i in 0..spokes {
            let (out, along) = ray(f32::from(i) / f32::from(spokes));
            let center = hub + out * (spoke * 0.5);
            self.block(center, x * 0.6, out * (spoke * 0.5), along * (rim * 0.3));
        }
        let boss = Vec3::splat(rim * 0.9);
        self.block(hub, x * 1.8, Vec3::Y * boss.y, Vec3::Z * boss.z);
    }

    // An axis-aligned box sums each corner once; a turned one sums them face
    // by face, each in its own order.
    fn block(&mut self, center: Vec3, x: Vec3, y: Vec3, z: Vec3) {
        if x.y == 0. && x.z == 0. && y.x == 0. && y.z == 0. && z.x == 0. && z.y == 0. {
            for dz in [-z, z] {
                for dy in [-y, y] {
                    self.0.push(center + dz + dy - x);
                    self.0.push(center + dz + dy + x);
                }
            }
            return;
        }
        let axes = [x, y, z, -x, -y, -z];
        for face in FACES {
            self.0
                .extend(face.map(|[a, b, c]| center + axes[a] + axes[b] + axes[c]));
        }
    }
}

/// The clipped-corner section of a turned part, as fractions of its radii.
const RING: [(f32, f32); 8] = [
    (-0.55, -1.),
    (0.55, -1.),
    (1., -0.55),
    (1., 0.55),
    (0.55, 1.),
    (-0.55, 1.),
    (-1., 0.55),
    (-1., -0.55),
];

/// Each corner of each face of a turned box names three offsets from the
/// centre in [x, y, z, -x, -y, -z], in the order they are summed.
const FACES: [[[usize; 3]; 4]; 6] = {
    const fn face(axis: usize, u: usize, v: usize) -> [[usize; 3]; 4] {
        [
            [axis, u + 3, v + 3],
            [axis, u, v + 3],
            [axis, u, v],
            [axis, u + 3, v],
        ]
    }
    [
        face(2, 0, 1),
        face(5, 0, 1),
        face(0, 2, 1),
        face(3, 2, 1),
        face(1, 0, 2),
        face(4, 0, 2),
    ]
};

/// The widths of every body that moves on a leg of this ribbon: a walker,
/// a walker with a load, and whatever is towed there.
pub(crate) fn bodies(ribbon: Ribbon) -> impl Iterator<Item = f64> {
    let vehicle = VEHICLES.on(ribbon).map(|(_, v)| 2. * v.half_width);
    [crate::basis::WIDTH, crate::basis::LOADED_WIDTH]
        .into_iter()
        .chain(vehicle)
}
