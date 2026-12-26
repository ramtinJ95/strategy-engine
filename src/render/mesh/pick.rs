//! Which site part a ray hits.

use super::*;

impl<'a> Mesh<'a> {
    pub fn pick(world: &'a World, cast: Cast, cutaway: Option<&str>) -> Option<(String, Part)> {
        Self::pick_sites(world.sites.iter(), cast, cutaway)
    }

    pub fn pick_sites(
        sites: impl Iterator<Item = (&'a String, &'a crate::PlacedSite)>,
        cast: Cast,
        cutaway: Option<&str>,
    ) -> Option<(String, Part)> {
        let (origin, step) = (cast.start, cast.delta);
        let mut nearest = cast.limit;
        // Model bounds include overhangs and open leaves. Allow for f32
        // corner rounding far from the origin or with a very wide view.
        let scale = origin.abs().max_element() + step.abs().max_element() * cast.limit;
        let ray = Cast {
            half: DVec3::splat(f64::from(16. * f32::EPSILON) * scale),
            ..cast
        };
        let mut selected = None;
        // Selection needs neither a GPU nor a route rebuild. Reuse scratch
        // space for the same site triangles used by the colour pass.
        let mut mesh = Self::default();
        // Double-sided ray/triangle intersection, clipped to the terrain hit.
        for (id, site) in sites {
            if site
                .support
                .as_ref()
                .is_some_and(|s| s.cap.is_some() && Some(s.level.as_str()) == cutaway)
            {
                continue;
            }
            if !ray.reaches(site.model.bounds) {
                continue;
            }
            mesh.vertices.clear();
            mesh.indices.clear();
            mesh.sections.clear();
            mesh.wet.clear();
            mesh.wet_chunks.clear();
            mesh.blocks.poses.clear();
            mesh.blocks.chunks.clear();
            mesh.blocks.roofs.clear();
            mesh.blocks.placed.clear();
            mesh.blocks.placed_bounds.clear();
            mesh.blocks.placed_roofs.clear();
            mesh.blocks.lights.clear();
            mesh.blocks.flues.clear();
            mesh.site(id, site, None, false);
            // Rotors are picked by the volume they sweep, which holds the
            // wheel at every angle it can be drawn.
            let model = &site.model;
            for rotor in &model.rotors {
                if let Some(depth) = rotor.swept(&model.pieces[rotor.pieces.clone()], origin, step)
                    && depth < nearest
                {
                    let section = model
                        .sections
                        .iter()
                        .find(|s| s.range.contains(&rotor.pieces.start));
                    nearest = depth;
                    selected = section.map(|s| (id, s.part));
                }
            }
            for section in &mesh.sections {
                if section.part == Part::Roof && Some(section.id) == cutaway {
                    continue;
                }
                for triangle in mesh.indices[section.range.clone()].as_chunks::<3>().0 {
                    let [a, b, c] =
                        triangle.map(|i| Vec3::from(mesh.vertices[i as usize].position).as_dvec3());
                    let edge = b - a;
                    let cross = step.cross(c - a);
                    let determinant = edge.dot(cross);
                    if determinant.abs() < 1e-7 {
                        continue;
                    }
                    let offset = origin - a;
                    let u = offset.dot(cross) / determinant;
                    if !(0.0..=1.0).contains(&u) {
                        continue;
                    }
                    let perpendicular = offset.cross(edge);
                    let v = step.dot(perpendicular) / determinant;
                    if v < 0. || u + v > 1. {
                        continue;
                    }
                    let depth = (c - a).dot(perpendicular) / determinant;
                    if depth >= 0. && depth < nearest {
                        nearest = depth;
                        selected = Some((id, section.part));
                    }
                }
            }
        }
        selected.map(|(id, part)| (id.clone(), part))
    }
}
