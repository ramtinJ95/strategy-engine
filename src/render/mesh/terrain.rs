//! The ground, its water and the roads and paths drawn over it.

use super::*;

impl<'a> Mesh<'a> {
    pub fn base_ground(world: &World) -> Self {
        let mut mesh = Self::datum(
            world
                .relief
                .as_ref()
                .filter(|f| f.grid.water.is_some())
                .map(|f| f.plan.side),
        );
        if let Some(field) = &world.relief {
            mesh.add_terrain(&field.grid, &field.fills, Some(field));
            for &fill in &field.fills {
                let start = mesh.indices.len();
                for (face, wall) in fill.faces(field) {
                    let paint = if wall {
                        [148, 135, 118, finish::STONE]
                    } else {
                        [151, 148, 101, finish::SCREE]
                    };
                    let indices = face.map(|p| mesh.vertex(p, paint));
                    mesh.indices.extend(indices);
                }
                mesh.chunks
                    .push(Chunk::new(start, mesh.indices.len(), fill.envelope(field)));
            }
        }
        if let Some(t) = world.terrace {
            mesh.terrace(t);
        }
        mesh
    }

    pub fn ground(world: &'a World) -> Self {
        let mut mesh = Self::base_ground(world);
        for (id, span) in world.spans.iter() {
            let start = mesh.indices.len();
            mesh.span(id, *span, world.spans.links(id));
            // Include the painted landing ribbons and their round caps.
            let [mut lo, mut hi] = span.envelope();
            let [_, across] = span.axes();
            let axis = [0, 2][across]; // XZ → XYZ
            lo[axis] -= 1. + ROAD_RADIUS;
            hi[axis] += 1. + ROAD_RADIUS;
            if span.north_terrace_x.is_some() {
                lo.z -= 2. * ROAD_RADIUS;
            }
            hi.y += 0.02;
            mesh.chunks
                .push(Chunk::new(start, mesh.indices.len(), [lo, hi]));
        }
        mesh
    }

    pub fn add_terrain(
        &mut self,
        field: &crate::terrain::Lattice,
        fills: &[crate::Fill],
        ground: Option<&crate::terrain::Field>,
    ) {
        let mut recent = [u32::MAX; 128];
        for tri in field.base_faces() {
            let face = tri.map(|p| self.corner(p, GRASS, &mut recent, false));
            self.indices.extend(face);
        }
        // One vertex per referenced lattice point, even on tile seams.
        let mut corners = vec![None; field.sample_count()];
        for (bounds, triangles) in field.patches(fills) {
            let start = self.indices.len();
            for triangle in triangles {
                // Face the cut in masonry, including its submerged portion.
                // Keep the solved bank geometry and the natural bed beyond.
                let lining = field
                    .water
                    .as_ref()
                    .is_some_and(|w| triangle.iter().any(|&i| w[i].depth > 0.))
                    && ground
                        .is_some_and(|g| triangle.iter().any(|&i| g.race_cut(field.vertex(i))));
                let face = triangle.map(|i| {
                    if lining {
                        return self.vertex(field.vertex(i), [109, 106, 91, finish::STONE]);
                    }
                    *corners[i].get_or_insert_with(|| {
                        let w = field.water.as_ref().map_or(0., |s| s[i].wetness);
                        self.vertex(
                            field.vertex(i),
                            [
                                (126. - 15. * w) as u8,
                                (f32::from(BANK_GREEN) - BANK_WET_SPAN * w) as u8,
                                (92. - 12. * w) as u8,
                                finish::SCREE,
                            ],
                        )
                    })
                });
                self.indices.extend(face);
                if field.water.is_some() {
                    for tri in field.water_faces(triangle) {
                        // The bed meets the surface at a clipped bank.
                        // A face average draws triangles across narrow races.
                        let face = tri.map(|p| {
                            let (current, depth) = field.flow_on(triangle, p);
                            let deep = (depth * 1.86).clamp(0., 1.);
                            self.corner(p, finish::water(current, deep), &mut recent, false)
                        });
                        self.wet.extend(face);
                    }
                }
            }
            self.chunks
                .push(Chunk::new(start, self.indices.len(), bounds));
            self.close_wet_chunk(bounds);
        }
    }

    pub(super) fn close_wet_chunk(&mut self, bounds: [DVec3; 2]) {
        if self.wet_chunks.last().map_or(0, |&(end, _)| end) < self.wet.len() {
            self.wet_chunks.push((self.wet.len(), bounds));
        }
    }

    /// Append the water faces set aside, whatever drew them, as the
    /// page's last run.
    pub fn close_water(&mut self) {
        let start = self.indices.len();
        let mut from = start;
        for (end, bounds) in self.wet_chunks.drain(..) {
            self.chunks.push(Chunk::new(from, start + end, bounds));
            from = start + end;
        }
        self.indices.append(&mut self.wet);
        self.water = start as u32..self.indices.len() as u32;
    }

    pub fn with_ribbons(mut self, scene: &Snapshot<'a>) -> Self {
        // Like the built-in upper link, paint over a removable cap must
        // disappear with it. Keep one contiguous exclusion per span.
        let mut lifted = std::collections::BTreeMap::<_, Vec<_>>::new();
        let roads = scene.roads().map(|r| (r, r.radius(), 0.02, ROAD));
        let paths = scene
            .paths
            .values()
            .flatten()
            .map(|r| (r, PATH_RADIUS, 0.012, PATH));
        for (road, radius, offset, paint) in roads.chain(paths) {
            let level = road.owner(scene.world);
            if let crate::Road::Native { native_width, .. } = road {
                let field = scene.world.relief.as_ref().expect("native road on relief");
                field
                    .native_ribbon(road, *native_width, |face| {
                        let indices =
                            face.map(|p| self.vertex(p.as_vec3() + Vec3::Y * offset, paint));
                        self.indices.extend(indices);
                    })
                    .expect("validated native road");
                continue;
            }
            let y = scene.world.road_height(road[0], level) as f32 + offset;
            let Some(span) = scene.world.spans.get(level) else {
                self.ribbon(road, radius as f32, y, paint);
                continue;
            };
            // The gap runs the full depth of this deck. Split crossing
            // strokes one radius back so the remaining round ends rest
            // on rock, even when both endpoints are far from the gap.
            let gap = span.opening().expanded(radius);
            if !road.windows(2).any(|p| gap.cuts(p[0], p[1])) {
                self.ribbon(road, radius as f32, y, paint);
                continue;
            }
            let [along, _] = span.axes();
            let (lo, hi) = (gap.min[along], gap.max[along]);
            for edge in road.windows(2) {
                let (mut a, mut b) = (edge[0], edge[1]);
                if a[along] > b[along] {
                    std::mem::swap(&mut a, &mut b);
                }
                if b[along] <= lo || a[along] >= hi {
                    self.ribbon(&[a, b], radius as f32, y, paint);
                    continue;
                }
                if a[along] < lo {
                    let end = a.lerp(b, (lo - a[along]) / (b[along] - a[along]));
                    self.ribbon(&[a, end], radius as f32, y, paint);
                    a = end;
                }
                if b[along] > hi {
                    let start = a.lerp(b, (hi - a[along]) / (b[along] - a[along]));
                    self.ribbon(&[start, b], radius as f32, y, paint);
                    b = start;
                }
                lifted
                    .entry(level)
                    .or_default()
                    .push(([a, b], radius, y, paint));
            }
        }
        if let Some(field) = &scene.world.relief
            && !field.decks.is_empty()
        {
            // A deck's sides stay open wherever an admitted leg meets them.
            // Only a decked world is admitted with its graph.
            let legs = scene.walked_bodies();
            for deck in field.decks.iter() {
                self.deck(deck, field, &legs, |_| true);
            }
        }
        if let Some(field) = &scene.world.relief {
            self.retaining(field, |_| true);
        }
        for (id, lines) in lifted {
            let start = self.indices.len();
            for (edge, radius, y, paint) in lines {
                self.ribbon(&edge, radius as f32, y, paint);
            }
            self.sections.push(Section {
                id,
                part: Part::Roof,
                range: start..self.indices.len(),
            });
        }
        self
    }

    /// Yard props ride with the ribbons that they keep clear of, so they
    /// are rebuilt whenever a road, path or plot changes. Each is one
    /// instance of its shared part, culled with its 16 m cell; a broken one
    /// is drawn by the piece.
    pub(crate) fn with_dressing<'p>(
        mut self,
        props: impl Iterator<Item = &'p crate::PlacedSite>,
    ) -> Self {
        let unit = crate::kit::parts::parts().id("block");
        for site in props {
            let model = &site.model;
            for p in &model.placements {
                // A light goes out with the part it burns in.
                let on = |l: &Light| l.of.as_deref().is_none_or(|of| site.holds(of));
                let at = (p.center, p.units, p.half);
                self.shine(p.part, at, &Default::default(), on);
            }
            // A whole prop has a placement for each of its fittings; what is left
            // of a broken one hangs still.
            let whole = site.plan.broken.is_empty();
            let mut fittings = site
                .dressing()
                .filter(|_| whole)
                .into_iter()
                .flat_map(|p| &p.fittings);
            for (i, &(shape, paint)) in model.pieces.iter().enumerate() {
                let mut motion = Motion::default();
                let (part, axes, center, [paint, wall]) = match (placement_at(model, i), shape) {
                    (Some(p), _) if p.pieces.start != i => continue,
                    (Some(p), _) => {
                        if let Some((f, hinge)) = fittings.next().and_then(|f| Some((f, f.hinge?)))
                        {
                            motion = Motion::hinged(
                                p.center + in_units(p.units, hinge.at - f.center),
                                in_units(p.units, hinge.along),
                            );
                        }
                        let axes = [0, 1, 2].map(|k| p.units[k] * p.half[k]);
                        (p.part, axes, p.center, p.slots)
                    }
                    (None, Shape::Block { center, axes }) => (unit, axes, center, [paint, [0; 4]]),
                    (None, Shape::Triangle(points)) => {
                        let face = points.map(|p| self.vertex(p, paint));
                        self.indices.extend(face);
                        continue;
                    }
                };
                let pose = Block {
                    center: center.to_array(),
                    paint,
                    axes: axes.map(|a| a.to_array()),
                };
                self.push_placed(part, pose, wall, motion, model.bounds);
            }
        }
        self.group_placements();
        self
    }

    /// Paint the native ribbons on ground that supplies its own cell corners,
    /// at the same lift as the resident ribbon. See `relief::paint_ribbon`.
    pub(crate) fn native_ribbons<'r>(
        mut self,
        roads: impl Iterator<Item = &'r crate::Road>,
        ground: Option<&crate::terrain::Field>,
        mut cell: impl FnMut(DVec2) -> Option<[DVec3; 4]>,
    ) -> Result<Self, &'static str> {
        for road in roads {
            if let crate::Road::Native { native_width, .. } = road {
                crate::terrain::paint_ribbon(road, *native_width, ground, &mut cell, |face| {
                    let indices = face.map(|p| self.vertex(p.as_vec3() + Vec3::Y * 0.02, ROAD));
                    self.indices.extend(indices);
                })?;
            }
        }
        Ok(self)
    }

    pub fn ribbons_at<'r>(
        mut self,
        roads: impl Iterator<Item = &'r crate::Road>,
        paths: impl Iterator<Item = &'r [DVec2]>,
        fitted: impl Iterator<Item = [Vec3; 3]>,
        elevation: impl Fn(DVec2) -> f32,
    ) -> Self {
        for road in roads {
            self.ribbon(road, road.radius() as f32, elevation(road[0]) + 0.02, ROAD);
        }
        for path in paths {
            self.ribbon(path, PATH_RADIUS as f32, elevation(path[0]) + 0.012, PATH);
        }
        for face in fitted {
            let indices = face.map(|p| self.vertex(p + Vec3::Y * 0.012, PATH));
            self.indices.extend(indices);
        }
        self
    }

    // Round caps also close the outside of each bend, without changing the route.
    pub(super) fn ribbon(&mut self, points: &[DVec2], radius: f32, height: f32, paint: Paint) {
        for edge in points.windows(2) {
            let a = ground(edge[0], height);
            let b = ground(edge[1], height);
            let offset = Vec3::Y.cross(b - a).normalize_or_zero() * radius;
            self.quad([a - offset, b - offset, b + offset, a + offset], paint);
        }
        for point in points {
            let c = ground(*point, height);
            self.disc(c, paint, |d| c + Vec3::new(d.x, 0., d.y) * radius);
        }
    }
}
