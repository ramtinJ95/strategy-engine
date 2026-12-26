//! Placed sites: their assemblies, rooms, part placements and lights.

use super::*;

impl<'a> Mesh<'a> {
    #[cfg(test)]
    pub fn sites(sites: &mut [(&'a str, &crate::PlacedSite)]) -> Self {
        Self::default().with_sites::<false>(sites)
    }

    // REFERENCE is instantiated only by the original-order graphics oracle.
    pub fn with_sites<const REFERENCE: bool>(
        mut self,
        sites: &mut [(&'a str, &crate::PlacedSite)],
    ) -> Self {
        debug_assert!(self.chunks.is_empty());
        let mesh = &mut self;
        let mut moving = Self::default();
        let mut tails = [Tail::default(), Tail::default()];
        mesh.chunks = chunks(sites, mesh.indices.len(), !REFERENCE, |id, site| {
            let start = mesh.indices.len();
            let first = mesh.sections.len();
            mesh.site(
                id,
                site,
                Some(&mut moving),
                !REFERENCE && (site.workshop() || site.defence()),
            );
            if !REFERENCE && site.door.is_some() {
                // Only fitted shells have the closed envelope and glazed
                // bays checked by the assembly sweeps.
                if site.construction.is_some() {
                    mesh.detach_room(first, site, &mut tails);
                }
                mesh.buildings.shells.push(Chunk::new(
                    start,
                    mesh.indices.len(),
                    site.model.bounds,
                ));
            }
            mesh.indices.len()
        });
        // The sun always keeps hearths, so spatial neighbours clip
        // together. Furnishings have direction-dependent exposure.
        tails[1]
            .spans
            .sort_by_key(|(_, room)| room.furnishing_order());
        for Tail { indices, spans } in tails {
            for (j, mut room) in spans {
                let start = mesh.indices.len();
                mesh.indices.extend_from_slice(
                    &indices[room.range.start as usize..room.range.end as usize],
                );
                let end = mesh.indices.len();
                let section = &mut mesh.sections[j];
                section.range = start..end;
                room.range = start as u32..end as u32;
                mesh.buildings.rooms.push(room);
            }
        }
        // Moving quads occupy a contiguous tail of the same vertex buffer.
        // Only rebase their indices: section and culling ranges stay intact.
        let first = mesh.vertices.len() as u32;
        mesh.moving_vertices = moving.vertices.len() as u32;
        for section in &mesh.sections {
            if section.part == Part::Door {
                for i in &mut mesh.indices[section.range.clone()] {
                    *i += first;
                }
            }
        }
        mesh.vertices.extend(moving.vertices);
        mesh.group_placements();
        self
    }

    // The fitted builder finishes with hearth, optional furniture, roof.
    // Slide only the roof forward. Section order and vertex IDs (including
    // the moving door tail) are unchanged; rebase each tail at page end.
    pub(super) fn detach_room(
        &mut self,
        first: usize,
        site: &crate::PlacedSite,
        tails: &mut [Tail; 2],
    ) {
        // Only a final Roof allows detachment, as before. without_roof
        // leaves Interior last, so the room stays in the shell for eye and sun.
        let Some((roof, body)) = self.sections[first..]
            .split_last_mut()
            .filter(|(last, _)| last.part == Part::Roof)
        else {
            return;
        };
        let shell = [Part::Floor, Part::Wall, Part::Door, Part::Door];
        let Some((prefix, room)) = body.split_at_checked(shell.len()) else {
            return;
        };
        if !prefix.iter().map(|s| s.part).eq(shell)
            || !(1..=tails.len()).contains(&room.len())
            || room.iter().any(|s| s.part != Part::Interior)
        {
            return;
        }
        for (j, section) in room.iter().enumerate() {
            let src = &self.indices[section.range.clone()];
            let corners = src
                .iter()
                .map(|&v| Vec3::from(self.vertices[v as usize].position));
            let tail = &mut tails[j];
            let start = tail.indices.len() as u32;
            tail.indices.extend_from_slice(src);
            let group = Room::new(
                site,
                self.buildings.shells.len(),
                j == 0,
                corners,
                start..tail.indices.len() as u32,
            );
            tail.spans.push((first + shell.len() + j, group));
        }
        let start = room[0].range.start;
        self.indices.copy_within(roof.range.clone(), start);
        roof.range = start..start + roof.range.len();
        self.indices.truncate(roof.range.end);
    }

    pub(super) fn site(
        &mut self,
        id: &'a str,
        site: &crate::PlacedSite,
        mut moving: Option<&mut Self>,
        instance_shell: bool,
    ) {
        let model = &site.model;
        let first = self.blocks.poses.len();
        // Adjacent facets on a crown or rock share many corners. A
        // match requires identical position and material. Raised crowns
        // retain all their corners to bound the upload size of a page.
        let mut recent = [u32::MAX; 128];
        let rates: Vec<f32> = model
            .rotors
            .iter()
            .map(|r| self.flow.map_or(0., |water| wrapped_rate(r.rate(water))))
            .collect();
        for (k, (part, pieces)) in model.parts().enumerate() {
            // Tree parts carry no section and so no rotor pieces.
            let base = model.sections.get(k).map(|s| s.range.start);
            let block_start = self.blocks.poses.len();
            let start = self.indices.len();
            // Gate poses replace the entire model on a closure; they never
            // use the continuously hinged door vertex buffer.
            let instance_blocks = instance_shell
                && (matches!(part, Part::Floor | Part::Wall | Part::Roof) || site.gate());
            for (j, (shape, paint)) in pieces.enumerate() {
                let index = base.map(|base| base + j);
                // Every rotor turns as one instanced rigid body, whatever
                // the site; without solved water (picking) it stands at rest.
                let motion = index
                    .and_then(|i| model.rotors.iter().position(|r| r.pieces.contains(&i)))
                    .map(|k| Motion {
                        spin: model.rotors[k].hub.extend(rates[k]).to_array(),
                        axle: model.rotors[k].axle.extend(0.).to_array(),
                    });
                // Drawing instances each shared part once. The picker
                // walks the pieces of a placement that stays put; it picks
                // a rotor by the volume it sweeps.
                if (moving.is_some() || motion.is_some())
                    && let Some(placement) = index.and_then(|i| placement_at(model, i))
                {
                    if moving.is_some() && index == Some(placement.pieces.start) {
                        let motion = motion.unwrap_or_default();
                        self.place(id, site, part, placement, motion);
                    }
                    continue;
                }
                let piece = self.indices.len();
                if let Some(motion) = motion {
                    if moving.is_some() {
                        let Shape::Block {
                            center,
                            axes: [x, y, z],
                        } = shape
                        else {
                            panic!("rotor pieces must be blocks");
                        };
                        crate::render::atlas::check_code(paint[3]);
                        let block = Block {
                            center: center.to_array(),
                            paint,
                            axes: [x, y, z].map(|v| v.to_array()),
                        };
                        let block_part = crate::kit::parts::parts().id("block");
                        self.push_placed(block_part, block, paint, motion, model.bounds);
                    }
                    continue;
                }
                if part == Part::Door
                    && !instance_blocks
                    && let Some(leaf) = moving.as_deref_mut()
                {
                    let Shape::Block {
                        center,
                        axes: [x, y, z],
                    } = shape
                    else {
                        panic!("door faces require quad corners");
                    };
                    // Even closed, each face needs its own ordered corners.
                    leaf.block_faces(center, x, y, z, paint);
                    self.indices.append(&mut leaf.indices);
                    continue;
                }
                match shape {
                    Shape::Triangle(points) => {
                        let face = points
                            .map(|p| self.corner(p, paint, &mut recent, model.tree.is_some()));
                        self.indices.extend(face);
                    }
                    Shape::Block {
                        center,
                        axes: [x, y, z],
                    } => {
                        // Keep hinged quads and room tails on their existing
                        // paths. Only static solids repeat.
                        if instance_blocks && paint[3] != finish::WATER {
                            crate::render::atlas::check_code(paint[3]);
                            // Ensure right-handed frame so BLOCK_CUBE faces stay outward CCW.
                            let z = if x.cross(y).dot(z) < 0. { -z } else { z };
                            self.blocks.poses.push(Block {
                                center: center.to_array(),
                                paint,
                                axes: [x, y, z].map(|v| v.to_array()),
                            });
                            continue;
                        }
                        self.oriented_block(center, x, y, z, paint);
                    }
                }
                if paint[3] == finish::WATER {
                    self.wet.extend_from_slice(&self.indices[piece..]);
                    self.indices.truncate(piece);
                }
            }
            if part == Part::Roof && block_start < self.blocks.poses.len() {
                self.blocks.roofs.insert(
                    id.to_owned(),
                    block_start as u32..self.blocks.poses.len() as u32,
                );
            }
            self.sections.push(Section {
                id,
                part,
                range: start..self.indices.len(),
            });
        }
        if first < self.blocks.poses.len() {
            self.blocks
                .chunks
                .push(Chunk::new(first, self.blocks.poses.len(), model.bounds));
        }
        self.close_wet_chunk(model.bounds);
    }

    // One instance per placement. A placement on a rotor turns with it.
    pub(super) fn place(
        &mut self,
        id: &str,
        site: &crate::PlacedSite,
        part: Part,
        placement: &crate::geometry::Placement,
        motion: Motion,
    ) {
        let [placed, wall] = placement.slots;
        if part == Part::Roof {
            self.blocks
                .placed_roofs
                .entry(id.to_owned())
                .or_default()
                .push(self.blocks.placed.len() as u32);
        }
        let [x, y, z] = placement.units;
        let half = placement.half;
        let pose = Block {
            center: placement.center.to_array(),
            paint: placed,
            axes: [x * half.x, y * half.y, z * half.z].map(|v| v.to_array()),
        };
        // Light inside a building leaves it only where no wall stands.
        let lit = !crate::kit::parts::parts().lights(placement.part).is_empty();
        let walls = if part == Part::Interior && lit {
            let floor = site.support.as_ref().map_or(0., |s| s.elevation) as f32;
            let raised = |w: RoomWall| RoomWall {
                top: w.top + floor,
                ..w
            };
            site.room_walls().into_iter().map(raised).collect()
        } else {
            std::sync::Arc::default()
        };
        let frame = (placement.center, placement.units, half);
        self.shine(placement.part, frame, &walls, |_| true);
        self.fume((id, site), placement.part, frame);
        self.push_placed(placement.part, pose, wall, motion, site.model.bounds);
    }

    /// Light the scene with those lights of a part placed here that are `on`.
    pub(super) fn shine(
        &mut self,
        part: crate::kit::parts::PartId,
        frame: PartFrame,
        walls: &std::sync::Arc<[RoomWall]>,
        on: impl Fn(&Light) -> bool,
    ) {
        for light in (crate::kit::parts::parts().lights(part).iter()).filter(|l| on(l)) {
            let (at, lead) = socket(frame, light.corner());
            self.blocks.lights.push(Lit {
                at,
                out: light
                    .out
                    .map_or(Vec3::ZERO, |o| in_units(frame.1, o.into())),
                lead,
                walls: walls.clone(),
                light,
            });
        }
    }

    /// Let the flues of a part placed on a site smoke.
    pub(super) fn fume(
        &mut self,
        (id, site): (&str, &crate::PlacedSite),
        part: crate::kit::parts::PartId,
        frame: PartFrame,
    ) {
        let parts = crate::kit::parts::parts();
        for (smoke, fire) in parts.smokes(part, &site.model.placements) {
            let (at, lead) = socket(frame, smoke.corner());
            // It starts and stops with the light of its fire.
            let fire = fire.map_or(frame, |f| (f.center, f.units, f.half));
            let (_, lit) = socket(fire, parts.lights(smoke.fire)[0].corner());
            self.blocks.flues.push(crate::render::smoke::Flue {
                site: id.into(),
                room: crate::render::smoke::Room::of(site),
                at,
                lit,
                lead,
                smoke,
            });
        }
    }

    pub(super) fn push_placed(
        &mut self,
        part: crate::kit::parts::PartId,
        block: Block,
        wall: Paint,
        Motion { spin, axle }: Motion,
        [lo, hi]: [DVec3; 2],
    ) {
        let placed = Placed {
            block,
            spin,
            axle,
            wall,
        };
        let parts = crate::kit::parts::parts();
        let [a, b] = if placed.moves() || placed.swings() {
            placed.around(parts.reach(part))
        } else {
            [lo, hi]
        };
        let [lo, hi] = [lo.min(a), hi.max(b)];
        let swing = f64::from(parts.drop(part, Vec3::from(block.axes[1]).length()));
        let bounds = [lo - swing, hi + swing];
        self.blocks.placed.push((part, placed));
        self.blocks.placed_bounds.push(bounds);
    }

    // Group placements by part so each part draws as one instance range.
    pub(super) fn group_placements(&mut self) {
        let blocks = &mut self.blocks;
        let mut order: Vec<u32> = (0..blocks.placed.len() as u32).collect();
        order.sort_by_key(|&i| blocks.placed[i as usize].0);
        let mut moved = vec![0; order.len()];
        for (new, &old) in order.iter().enumerate() {
            moved[old as usize] = new as u32;
        }
        blocks.placed = order.iter().map(|&i| blocks.placed[i as usize]).collect();
        blocks.placed_bounds = order
            .iter()
            .map(|&i| blocks.placed_bounds[i as usize])
            .collect();
        for roof in blocks.placed_roofs.values_mut() {
            for i in roof.iter_mut() {
                *i = moved[*i as usize];
            }
            roof.sort_unstable();
        }
    }
}
