//! Static buffers have independent lifetimes. Build a replacement before
//! publishing it so a failed edit cannot corrupt the last good frame.
use super::{Mesh, Part, Renderer, gpu, visibility::Chunk};
use crate::{PlacedSite, Relief, Side, Terrace, World, geometry::Model};
use glam::DVec2;
use serde::Serialize;
use std::{collections::BTreeMap, ops::Range, sync::Arc};
use wgpu::util::DeviceExt;

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct StaticUpload {
    pub terrain_bytes: u64,
    pub ribbon_bytes: u64,
    pub site_bytes: u64,
    pub site_pages: usize,
    pub rerouted: bool,
}

pub(crate) struct Page {
    pub(super) vertices: gpu::Buffer,
    pub(super) indices: gpu::Buffer,
    pub(super) count: u32,
    pub(super) chunks: Vec<Chunk>,
    pub(super) roofs: BTreeMap<String, Range<u32>>,
}

impl Page {
    pub(crate) fn bytes(&self) -> u64 {
        self.vertices.size() + self.indices.size()
    }
}

struct Sites {
    // ID-ordered, independent of the order used to batch triangles.
    members: Vec<(String, Arc<Model>)>,
    page: Page,
}

impl Sites {
    fn matches(&self, group: &[(&str, &PlacedSite)]) -> bool {
        self.members.len() == group.len()
            && self
                .members
                .iter()
                .zip(group)
                .all(|((id, model), (name, site))| id == name && Arc::ptr_eq(model, &site.model))
    }
}

// Routes depend on the ordered plots (including prop footprints), not on
// wall kits, door swings or paint. Terrain changes also invalidate ribbons.
#[derive(Clone, Copy, PartialEq)]
struct Plot {
    min: DVec2,
    max: DVec2,
    door: Option<Side>,
    disconnected: bool,
}

struct Ribbons {
    auto: bool,
    roads: BTreeMap<String, Vec<DVec2>>,
    plots: Vec<Plot>,
    page: Option<Page>,
}

impl Ribbons {
    fn plots(world: &World) -> impl Iterator<Item = Plot> {
        world.sites.values().map(|s| {
            let bounds = s.setback();
            Plot {
                min: bounds.min,
                max: bounds.max,
                door: s.door,
                disconnected: s.disconnected,
            }
        })
    }

    fn matches(&self, world: &World) -> bool {
        self.auto == world.auto_roads
            && self.roads == world.roads
            && Self::plots(world).eq(self.plots.iter().copied())
    }
}

pub(crate) struct Geometry {
    pub(super) ceiling: f32,
    terrain: (Option<Relief>, Option<Terrace>),
    ground: Arc<Page>,
    ribbons: Arc<Ribbons>,
    sites: BTreeMap<(i32, i32, usize), Arc<Sites>>,
    pub upload: StaticUpload,
    #[cfg(test)]
    pub(super) disable_culling: bool,
}

pub(crate) trait Scene {
    fn pages(&self) -> impl Iterator<Item = &Page>;
    fn ceiling(&self) -> f32;
    fn last_upload(&self) -> StaticUpload;
    #[cfg(test)]
    fn disable_culling(&self) -> bool {
        false
    }
    fn sizes(&self) -> (u64, u64) {
        self.pages().fold((0, 0), |(v, i), p| {
            (v + p.vertices.size(), i + p.indices.size())
        })
    }
}

impl Scene for Geometry {
    fn pages(&self) -> impl Iterator<Item = &Page> {
        std::iter::once(self.ground.as_ref())
            .chain(&self.ribbons.page)
            .chain(self.sites.values().map(|s| &s.page))
    }
    fn ceiling(&self) -> f32 {
        self.ceiling
    }
    fn last_upload(&self) -> StaticUpload {
        self.upload
    }
    #[cfg(test)]
    fn disable_culling(&self) -> bool {
        self.disable_culling
    }
}

/// CPU staging runs on the region worker. Roof sections borrow site IDs;
/// streamed previews are roofs-on and need no per-site draw exclusions.
pub(crate) struct RegionMeshes {
    terrain: Mesh<'static>,
    sites: Mesh<'static>,
}

impl RegionMeshes {
    pub(crate) fn prepare(
        grid: &crate::terrain::Lattice,
        sites: &BTreeMap<String, PlacedSite>,
    ) -> Self {
        let mut terrain = Mesh::default();
        terrain.add_terrain(grid);
        let mut members: Vec<_> = sites.iter().map(|(id, s)| (id.as_str(), s)).collect();
        let Mesh {
            vertices,
            indices,
            chunks,
            ..
        } = Mesh::sites(&mut members);
        Self {
            terrain,
            sites: Mesh {
                vertices,
                indices,
                chunks,
                ..Default::default()
            },
        }
    }
}

impl Renderer {
    pub(crate) fn upload(
        &self,
        world: &World,
        previous: Option<&Geometry>,
    ) -> Result<Geometry, String> {
        let mut upload = StaticUpload::default();
        let terrain = (world.relief.as_ref().map(|f| f.plan), world.terrace);
        let same_ground = previous.filter(|old| old.terrain == terrain);
        let ground = if let Some(old) = same_ground {
            old.ground.clone()
        } else {
            let page = self.page(Mesh::ground(world))?;
            upload.terrain_bytes = page.bytes();
            Arc::new(page)
        };
        let ribbons = if let Some(old) = same_ground.filter(|old| old.ribbons.matches(world)) {
            old.ribbons.clone()
        } else {
            upload.rerouted = true;
            let mesh = Mesh::ribbons(&world.snapshot());
            let page = (!mesh.indices.is_empty())
                .then(|| self.page(mesh))
                .transpose()?;
            upload.ribbon_bytes = page.as_ref().map_or(0, Page::bytes);
            Arc::new(Ribbons {
                auto: world.auto_roads,
                roads: world.roads.clone(),
                plots: Ribbons::plots(world).collect(),
                page,
            })
        };

        // Keep ordinary plots together by 64 m square. Dense stands use
        // smaller ID-ordered pages: six oaks fit in 64 KiB even without
        // any corner reuse on their 140 foliage triangles.
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        let mut trees = BTreeMap::<_, usize>::new();
        for (id, site) in &world.sites {
            let page = |x: f64| ((x + 32.) / 64.).floor() as i32;
            let (z, x) = (page(site.center.y), page(site.center.x));
            let batch = if site.high_crown {
                let count = trees.entry((z, x)).or_default();
                let batch = 1 + *count / 6;
                *count += 1;
                batch
            } else {
                0
            };
            groups
                .entry((z, x, batch))
                .or_default()
                .push((id.as_str(), site));
        }
        let mut sites = BTreeMap::new();
        for (key, mut group) in groups {
            let old = previous.and_then(|g| g.sites.get(&key));
            let batch = if let Some(old) = old.filter(|s| s.matches(&group)) {
                old.clone()
            } else {
                let members = group
                    .iter()
                    .map(|&(id, s)| (id.to_owned(), s.model.clone()))
                    .collect();
                let page = self.page(Mesh::sites(&mut group))?;
                upload.site_bytes += page.bytes();
                upload.site_pages += 1;
                Arc::new(Sites { members, page })
            };
            sites.insert(key, batch);
        }
        Ok(Geometry {
            ceiling: world.ceiling(),
            terrain,
            ground,
            ribbons,
            sites,
            upload,
            #[cfg(test)]
            disable_culling: false,
        })
    }

    // The Highlands pass stays at y=0. Only the small baked road network
    // and ground plane are always resident. No whole-world route query.
    pub(crate) fn region_base(
        &self,
        roads: &[Vec<DVec2>],
        paths: &[Vec<DVec2>],
    ) -> Result<Vec<Page>, String> {
        Ok(vec![
            self.page(Mesh::ground(&World::default()))?,
            self.page(Mesh::ribbons_at(roads.iter(), paths.iter(), |_| 0.))?,
        ])
    }

    pub(crate) fn region_pages(
        &self,
        meshes: RegionMeshes,
    ) -> Result<(Vec<Page>, StaticUpload), String> {
        let mut pages = Vec::with_capacity(2);
        let mut upload = StaticUpload::default();
        if !meshes.terrain.indices.is_empty() {
            let page = self.page(meshes.terrain)?;
            upload.terrain_bytes = page.bytes();
            pages.push(page);
        }
        if !meshes.sites.indices.is_empty() {
            let page = self.page(meshes.sites)?;
            upload.site_bytes = page.bytes();
            upload.site_pages = 1;
            pages.push(page);
        }
        Ok((pages, upload))
    }

    fn page(&self, mesh: Mesh<'_>) -> Result<Page, String> {
        let bytes = bytemuck::cast_slice(&mesh.vertices);
        let index_bytes = bytemuck::cast_slice(&mesh.indices);
        if bytes.len().max(index_bytes.len()) as u64 > self.device.limits().max_buffer_size
            || mesh.indices.len() > u32::MAX as usize
        {
            return Err("scene exceeds the device vertex or index buffer limit".into());
        }
        let vertices = self
            .device
            .create_buffer_init(&gpu::util::BufferInitDescriptor {
                label: Some("settlement"),
                contents: bytes,
                usage: gpu::BufferUsages::VERTEX,
            });
        let indices = self
            .device
            .create_buffer_init(&gpu::util::BufferInitDescriptor {
                label: Some("settlement indices"),
                contents: index_bytes,
                usage: gpu::BufferUsages::INDEX,
            });
        Ok(Page {
            vertices,
            indices,
            count: mesh.indices.len() as u32,
            chunks: mesh.chunks,
            roofs: mesh
                .sections
                .into_iter()
                .filter(|s| s.part == Part::Roof)
                .map(|s| (s.id.to_owned(), s.range.start as u32..s.range.end as u32))
                .collect(),
        })
    }
}
