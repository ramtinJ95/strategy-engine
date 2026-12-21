//! A cart is kit parts plus the same load recipes a carrier wears, packed
//! into its bed. Measured in metres from the middle of the axle.
use super::villager::Rig;
use super::{BodyVertex, Load, Rigid, Vec3};
use crate::kit::{cart::CART, villagers::Recipe, villagers::VILLAGERS};
use std::ops::Range;

impl Rigid {
    /// One run per load, appended to the shared template buffer.
    pub(in crate::render) fn templates(vertices: &mut Vec<BodyVertex>) -> Vec<Range<u32>> {
        let mut rig = Rig::default();
        for part in &CART.parts {
            rig.shape(Vec3::ZERO, part, 1.);
        }
        let body = rig.vertices;
        let loads = std::iter::once(None).chain(VILLAGERS.recipes().map(|(_, r)| Some(r)));
        let ranges: Vec<_> = loads
            .map(|load| {
                let start = vertices.len() as u32;
                vertices.extend_from_slice(&body);
                if let Some(recipe) = load {
                    vertices.extend(packed(recipe));
                }
                start..vertices.len() as u32
            })
            .collect();
        debug_assert_eq!(ranges.len(), Load::count());
        ranges
    }
}

// Copies fill the bed row by row, then layer by layer, centred on it.
fn packed(recipe: &Recipe) -> Vec<BodyVertex> {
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
    let bed = &CART.bed;
    let [cols, rows] = [(bed.size[0], size.x), (bed.size[1], size.z)]
        .map(|(room, need)| ((room / need).floor() as u32).max(1));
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
    out
}
