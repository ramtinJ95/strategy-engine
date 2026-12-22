//! Static buffers have independent lifetimes. Build a replacement before
//! publishing it so a failed edit cannot corrupt the last good frame.
use super::{
    Mesh, Part, Renderer, gpu,
    trees::Stand,
    visibility::{Buildings, Chunk},
};
use crate::{PlacedSite, Relief, Side, Terrace, World, geometry::Model};
use glam::{DVec2, DVec3};
use serde::Serialize;
use std::{collections::BTreeMap, ops::Range, sync::Arc};
use wgpu::util::DeviceExt;

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct StaticUpload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wear_bytes: Option<u64>,
    pub terrain_bytes: u64,
    pub ribbon_bytes: u64,
    pub site_bytes: u64,
    pub site_pages: usize,
    pub rerouted: bool,
}

impl StaticUpload {
    pub(crate) fn geometry_bytes(self) -> u64 {
        self.terrain_bytes + self.ribbon_bytes + self.site_bytes
    }
}

pub(crate) struct Page {
    pub(super) vertices: gpu::Buffer,
    pub(super) blocks: Option<Box<BlockBatch>>,
    pub(super) count: u32,
    pub(super) chunks: Vec<Chunk>,
    /// The water surface's indices, which the camera draws in its own
    /// pass after every solid surface. Empty without water.
    pub(super) water_run: Range<u32>,
    pub(super) kind: Kind,
    /// Unique in this process. A page never changes after upload, so a
    /// different list of serials is a different resident scene.
    pub(super) serial: u64,
    #[cfg(any(test, feature = "viewer"))]
    water: Water,
}

fn next_serial() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// What the page's water shows of the solved flow.
#[cfg(any(test, feature = "viewer"))]
#[derive(Default)]
pub(super) struct Water {
    vertices: u32,
    /// Sum of the vertices' solved surface speeds in m/s.
    speed: f32,
    /// Rotor pieces that the water turns.
    turning: u32,
    /// World bounds of the faces that carry a current, one box per
    /// occupied cell, so a long river never counts as in view everywhere.
    moving: Vec<Chunk>,
    /// World bounds each turning rotor sweeps.
    rotors: Vec<Chunk>,
}

#[cfg(any(test, feature = "viewer"))]
impl Water {
    /// Side of a moving-water cell, in metres.
    const CELL: f64 = 8.;

    pub(super) fn of(mesh: &Mesh) -> Self {
        let (vertices, indices) = (&mesh.vertices, &mesh.indices);
        let current = |v: &super::mesh::Vertex| super::mesh::water_current(v.paint);
        let mut water = Self::default();
        for c in vertices.iter().filter_map(current) {
            water.vertices += 1;
            water.speed += c.length();
        }
        // Each face joins the cell of its first corner, whole, so the boxes
        // enclose every moving face without padding. Water set aside until
        // the page closes counts the same as water already in its run.
        let mut cells = BTreeMap::<[i64; 2], [glam::DVec3; 2]>::new();
        for face in [indices, &mesh.wet].map(|s| s.as_chunks::<3>().0).concat() {
            let corners = face.map(|i| &vertices[i as usize]);
            if !corners
                .iter()
                .any(|v| current(v).is_some_and(|c| c != glam::Vec2::ZERO))
            {
                continue;
            }
            let [a, b, c] = corners.map(|v| glam::Vec3::from(v.position).as_dvec3());
            let key = [a.x, a.z].map(|c| (c / Self::CELL).floor() as i64);
            let bounds = cells.entry(key).or_insert([a, a]);
            *bounds = [
                bounds[0].min(a).min(b).min(c),
                bounds[1].max(a).max(b).max(c),
            ];
        }
        water.moving = cells
            .into_values()
            .map(|bounds| Chunk::new(0, 0, bounds))
            .collect();
        // A turning rotor moves with the surface clock, wherever it stands.
        let parts = crate::kit::parts::parts();
        for bounds in mesh
            .blocks
            .placed
            .iter()
            .filter_map(|(part, p)| p.sweep(parts.reach(*part)))
        {
            water.turning += 1;
            water.rotors.push(Chunk::new(0, 0, bounds));
        }
        water
    }

    /// Whether anything the surface clock animates can be in this
    /// world-space view: a turning rotor, or a face that carries a current
    /// when the water surface is drawn.
    pub(super) fn moves_in(&self, view: glam::Mat4, surface: bool) -> bool {
        let moving = if surface { &self.moving[..] } else { &[] };
        moving
            .iter()
            .chain(&self.rotors)
            .any(|bounds| !bounds.outside(view))
    }
}

pub(super) struct BlockBatch {
    pub poses: gpu::Buffer,
    pub count: u32,
    /// Shared part placements, if the page has any.
    pub parts: Option<PartBatch>,
    pub chunks: Vec<Chunk>,
    pub roofs: BTreeMap<String, Range<u32>>,
}

pub(super) struct PartBatch {
    pub instances: gpu::Buffer,
    /// Contiguous instances of one part in one 16 m cell, with the
    /// bounds that every pass culls them by.
    pub chunks: Vec<Chunk>,
    /// Each part's run of `chunks`, which tile its instances in order.
    pub parts: Vec<(crate::kit::parts::PartId, Range<usize>)>,
    /// Sorted instance indices in each site's roof, hidden with it.
    pub roofs: BTreeMap<String, Vec<u32>>,
    /// The placements on rotors, which a rebuilt page carries each
    /// rotor's phase from.
    pub turning: Vec<super::mesh::Placed>,
    /// Sorted indices of the instances that turn now: their pose
    /// follows the clock, so a cached depth map can't hold them.
    pub moving: Vec<u32>,
}

// Placements are grouped by part and sites arrive in cell order, so
// every run of one part in one cell is contiguous.
fn part_chunks(
    placed: &[(crate::kit::parts::PartId, super::mesh::Placed)],
    bounds: &[[glam::DVec3; 2]],
) -> (Vec<Chunk>, Vec<(crate::kit::parts::PartId, Range<usize>)>) {
    let cell = |[lo, hi]: [glam::DVec3; 2]| {
        let c = (lo + hi) * 0.5;
        ((c.z / 16.).floor() as i64, (c.x / 16.).floor() as i64)
    };
    let (mut chunks, mut parts) = (Vec::new(), Vec::<(_, Range<usize>)>::new());
    let mut start = 0;
    while start < placed.len() {
        let key = (placed[start].0, cell(bounds[start]));
        let mut end = start + 1;
        let [mut lo, mut hi] = bounds[start];
        while end < placed.len() && (placed[end].0, cell(bounds[end])) == key {
            lo = lo.min(bounds[end][0]);
            hi = hi.max(bounds[end][1]);
            end += 1;
        }
        match parts.last_mut() {
            Some((part, run)) if *part == key.0 => run.end += 1,
            _ => parts.push((key.0, chunks.len()..chunks.len() + 1)),
        }
        chunks.push(Chunk::new(start, end, [lo, hi]));
        start = end;
    }
    (chunks, parts)
}

pub(super) enum Kind {
    Indexed {
        buildings: Buildings,
        first_moving: u32,
        indices: gpu::Buffer,
        roofs: BTreeMap<String, Range<u32>>,
    },
    Trees {
        fir: bool,
        max_radius: f32,
    },
}

impl Page {
    pub(crate) fn index_bytes(&self) -> u64 {
        match &self.kind {
            Kind::Indexed { indices, .. } => indices.size(),
            Kind::Trees { .. } => 0,
        }
    }

    pub(crate) fn vertex_bytes(&self) -> u64 {
        self.vertices.size()
            + self.blocks.as_ref().map_or(0, |b| {
                b.poses.size() + b.parts.as_ref().map_or(0, |p| p.instances.size())
            })
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.vertex_bytes() + self.index_bytes()
    }
}

struct Sites {
    // ID-ordered, independent of the order used to batch triangles.
    members: Vec<(String, Arc<Model>)>,
    /// Rotor rates the page was built with; the water can change them.
    rates: Vec<f32>,
    page: Page,
}

// Dense streets keep fine-grained edits. Sparse scenery batches by
// species across a wider patch, still culled in 16 m chunks.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Batch {
    Solid,
    Cap(usize),
    Stand { fir: bool, dense: bool },
}
type Cell = (Batch, i32, i32);
type PageKey = (Cell, usize);
type Groups<'a> = BTreeMap<PageKey, Vec<(&'a str, &'a PlacedSite)>>;

fn site_groups<'a>(world: &'a World, previous: Option<&Geometry>) -> Groups<'a> {
    let mut groups = Groups::new();
    // Keep existing trees in their spatial cell's overflow pages. A
    // deletion leaves a reusable vacancy, never a cascade of renumbering.
    let mut old = BTreeMap::new();
    if let Some(previous) = previous {
        for (&key, page) in &previous.sites {
            if key.1 != 0 {
                for (id, _) in &page.members {
                    old.insert(id.as_str(), key);
                }
            }
        }
    }
    let mut incoming = Vec::new();
    for (id, site) in &world.sites {
        let member = (id.as_str(), site);
        if let Some(cap) = site.support.as_ref().and_then(|s| s.cap) {
            groups
                .entry(((Batch::Cap(cap), 0, 0), 0))
                .or_default()
                .push(member);
            continue;
        }
        let cell = |p: f64, side: f64| ((p + 0.5 * side) / side).floor() as i32;
        let dense = site.high_crown;
        let Some(tree) = &site.model.form else {
            // Batch neighbouring streets now that they no longer carry
            // tree copies. Keep the 16 m visibility and roof sections.
            let z = cell(site.center.y, 128.);
            let x = cell(site.center.x, 64.);
            groups
                .entry(((Batch::Solid, z, x), 0))
                .or_default()
                .push(member);
            continue;
        };
        let tree_cell = |p: f64| {
            if dense {
                (p / 64.).floor() as i32
            } else {
                cell(p, 256.)
            }
        };
        let batch = Batch::Stand {
            fir: tree.fir(),
            dense,
        };
        let key = (batch, tree_cell(site.center.y), tree_cell(site.center.x));
        if let Some(&page) = old.get(id.as_str()).filter(|k| k.0 == key) {
            groups.entry(page).or_default().push(member);
        } else {
            incoming.push((key, member));
        }
    }
    incoming.sort_by_key(|&(cell, (_, site))| {
        let p = (site.center / 8.).floor().as_ivec2();
        (cell, p.y.div_euclid(2), p.x.div_euclid(2), p.y, p.x)
    });
    let mut next = BTreeMap::new();
    for (key, member) in incoming {
        let capacity = if matches!(key.0, Batch::Stand { dense: false, .. }) {
            64
        } else {
            12
        };
        let slot = next.entry(key).or_insert(1);
        while groups
            .get(&(key, *slot))
            .is_some_and(|g| g.len() == capacity)
        {
            *slot += 1;
        }
        groups.entry((key, *slot)).or_default().push(member);
    }
    for ((_, slot), group) in &mut groups {
        if *slot != 0 {
            group.sort_by_key(|&(id, _)| id);
        }
    }
    groups
}

#[test]
fn dense_pages_finish_one_culling_chunk_before_starting_the_next() {
    // Two adjacent 16 m chunks. Each holds exactly one page, split
    // across two 8 m rows. Sorting by row first would mix both chunks.
    for origin in [-32., 0.] {
        let mut world = World::default();
        for i in 0..24 {
            let x = origin + (i / 12 * 16 + i % 6 * 2 + 1) as f64;
            let z = origin + (i / 6 % 2 * 8 + 1) as f64;
            let mut oak = crate::Site::new([x, z], [1.; 2], None);
            oak.prop = Some(crate::Prop::Oak);
            oak.high_crown = true;
            world.place(format!("oak{i}"), oak).unwrap();
        }
        let groups = site_groups(&world, None);
        assert_eq!(groups.len(), 2);
        for (i, group) in groups.values().enumerate() {
            assert_eq!(group.len(), 12);
            assert!(
                group
                    .iter()
                    .all(|(_, site)| { (site.center.x / 16.).floor() == origin / 16. + i as f64 })
            );
        }
    }
}

impl Sites {
    fn rates(world: &World, group: &[(&str, &PlacedSite)]) -> Vec<f32> {
        group
            .iter()
            .flat_map(|(_, site)| &site.model.rotors)
            .map(|rotor| super::mesh::wrapped_rate(rotor.rate(|p| Some(world.water(p)))))
            .collect()
    }

    fn matches(&self, world: &World, group: &[(&str, &PlacedSite)]) -> bool {
        self.rates == Self::rates(world, group)
            && self.members.len() == group.len()
            && self
                .members
                .iter()
                .zip(group)
                .all(|((id, model), (name, site))| id == name && Arc::ptr_eq(model, &site.model))
    }
}

// Routes depend on the ordered plots (including prop footprints), not on
// wall kits, door swings or paint. Terrain changes also invalidate ribbons.
// Yard props ride on the ribbon page: each building's yard key counts too.
#[derive(Clone, PartialEq)]
struct Plot {
    support: Option<Arc<crate::SiteSupport>>,
    min: DVec2,
    max: DVec2,
    door: Option<Side>,
    disconnected: bool,
    yard: Option<crate::dressing::YardKey>,
}

struct Ribbons {
    auto: bool,
    roads: BTreeMap<String, crate::Road>,
    plots: Vec<Plot>,
    can_pack: bool,
    surface: Surface,
}

enum Surface {
    Separate {
        ground: Arc<Page>,
        roads: Option<Page>,
    },
    // One small background batch. Retain the immutable prefix so a door
    // edit can replace the page without running the route solver.
    Packed {
        base: Mesh<'static>,
        terrain_bytes: u64,
    },
}

impl Ribbons {
    fn plots(world: &World) -> impl Iterator<Item = Plot> {
        world.sites.iter().map(|(id, s)| {
            let bounds = s.setback();
            Plot {
                support: s.support.clone().filter(|_| s.level.is_some()),
                min: bounds.min,
                max: bounds.max,
                door: s.door,
                disconnected: s.disconnected,
                yard: crate::dressing::yard_key(world, id, s),
            }
        })
    }

    fn matches(&self, world: &World) -> bool {
        self.auto == world.auto_roads
            && self.roads == world.roads
            && Self::plots(world).eq(self.plots.iter().cloned())
    }
}

#[test]
fn underpass_door_key_and_ribbon_use_the_lower_street() {
    let world = super::tests::load("underpass-house");
    let (_, plot) = world
        .sites
        .keys()
        .zip(Ribbons::plots(&world))
        .find(|(id, _)| id.as_str() == "low")
        .unwrap();
    assert_eq!(plot.door, Some(Side::West));
    let support = plot.support.unwrap();
    assert_eq!(support.level, "ground");
    assert_eq!(support.elevation, 0.);
    let snapshot = world.snapshot();
    let mesh = Mesh::default().with_ribbons(&snapshot);
    // Centres of the three 0.5 m path discs, 12 mm above the ground.
    for x in [4.5, 3.75, 0.] {
        assert!(mesh.vertices.iter().any(|v| v.position == [x, 0.012, 4.]));
    }
}

#[derive(Default, PartialEq)]
struct TerrainKey {
    relief: Option<(Relief, Vec<crate::Fill>)>,
    terrace: Option<Terrace>,
    hydrology: Option<crate::Hydrology>,
    spans: BTreeMap<String, crate::Span>,
    /// Road beds reshape the ground they cross.
    beds: Vec<crate::Road>,
}

pub(crate) struct Geometry {
    pub(super) heights: [f32; 2],
    terrain: TerrainKey,
    ribbons: Arc<Ribbons>,
    sites: BTreeMap<PageKey, Arc<Sites>>,
    pub upload: StaticUpload,
    #[cfg(test)]
    pub(super) disable_culling: bool,
}

pub(crate) trait Scene {
    fn pages(&self) -> impl Iterator<Item = &Page>;
    fn height_bounds(&self) -> [f32; 2];
    /// Metres from the origin to the edge of the land, past which the
    /// ground only fills the view, or zero where a scene has no such edge.
    fn land(&self) -> f32 {
        0.
    }
    fn last_upload(&self) -> StaticUpload;
    #[cfg(test)]
    fn disable_culling(&self) -> bool {
        false
    }
    fn sizes(&self) -> (u64, u64) {
        self.pages().fold((0, 0), |(v, i), p| {
            (v + p.vertex_bytes(), i + p.index_bytes())
        })
    }
    #[cfg(any(test, feature = "viewer"))]
    /// Mean solved surface speed over the resident water in m/s, as
    /// uploaded.
    fn surface_current(&self) -> f32 {
        let (count, sum) = self.pages().fold((0, 0.), |(n, s), p| {
            (n + p.water.vertices, s + p.water.speed)
        });
        if count == 0 { 0. } else { sum / count as f32 }
    }
    #[cfg(any(test, feature = "viewer"))]
    /// Resident rotor pieces that the uploaded water turns.
    fn turning_pieces(&self) -> u32 {
        self.pages().map(|p| p.water.turning).sum()
    }
    #[cfg(any(test, feature = "viewer"))]
    /// Whether anything the surface clock animates can be in this
    /// world-space view, with or without the water surface drawn.
    fn animated_in(&self, view: glam::Mat4, surface: bool) -> bool {
        self.pages().any(|p| p.water.moves_in(view, surface))
    }
}

impl Scene for Geometry {
    fn pages(&self) -> impl Iterator<Item = &Page> {
        let surface = match &self.ribbons.surface {
            Surface::Separate { ground, roads } => [Some(ground.as_ref()), roads.as_ref()],
            Surface::Packed { .. } => [None, None],
        };
        surface
            .into_iter()
            .flatten()
            .chain(self.sites.values().map(|s| &s.page))
    }
    fn height_bounds(&self) -> [f32; 2] {
        self.heights
    }
    fn last_upload(&self) -> StaticUpload {
        self.upload
    }
    #[cfg(test)]
    fn disable_culling(&self) -> bool {
        self.disable_culling
    }
}

// Sections borrow site IDs. Keep the same owned exclusions for resident
// uploads and for worker staging, which outlives those borrows.
fn roof_ranges(mesh: &Mesh<'_>) -> BTreeMap<String, Range<u32>> {
    mesh.sections
        .iter()
        .filter(|s| s.part == Part::Roof)
        .map(|s| (s.id.to_owned(), s.range.start as u32..s.range.end as u32))
        .collect()
}

pub(crate) struct RegionMeshes {
    terrain: Mesh<'static>,
    sites: Mesh<'static>,
    roofs: BTreeMap<String, Range<u32>>,
    stands: [Stand; 2],
}

impl RegionMeshes {
    /// Lay native ribbons over this region's ground. `cell` returns None
    /// for cells that a neighbouring region owns and paints.
    pub(crate) fn with_roads<'r>(
        mut self,
        roads: impl Iterator<Item = &'r crate::Road>,
        ground: Option<&crate::terrain::Field>,
        legs: &[([DVec2; 2], f64)],
        cell: impl FnMut(DVec2) -> Option<[DVec3; 4]>,
    ) -> Result<Self, &'static str> {
        let mut cell = cell;
        if let Some(field) = ground {
            for deck in field.decks.iter() {
                if cell(((deck.a + deck.b) * 0.5).floor()).is_some() {
                    self.terrain.deck(deck, field, legs);
                }
            }
            let owned: std::collections::HashSet<_> = (field.retained().iter())
                .map(|c| c.nw)
                .filter(|nw| cell(nw.as_dvec2()).is_some())
                .collect();
            self.terrain
                .retaining(field, |nw| owned.contains(&nw.as_ivec2()));
        }
        self.terrain = std::mem::take(&mut self.terrain).native_ribbons(roads, ground, cell)?;
        Ok(self)
    }

    #[cfg(test)]
    pub(crate) fn prepare(
        grid: &crate::terrain::Lattice,
        sites: &BTreeMap<String, PlacedSite>,
    ) -> Self {
        Self::prepare_with::<false>(grid, sites, None)
    }

    pub(crate) fn prepare_with<const REFERENCE: bool>(
        grid: &crate::terrain::Lattice,
        sites: &BTreeMap<String, PlacedSite>,
        ground: Option<&crate::terrain::Field>,
    ) -> Self {
        let mut terrain = Mesh::default();
        terrain.add_terrain(grid, &[], ground);
        let mut members = Vec::new();
        let mut stands = [Vec::new(), Vec::new()];
        for (id, s) in sites {
            let group = match &s.model.form {
                None => &mut members,
                Some(t) => &mut stands[usize::from(t.fir())],
            };
            group.push((id.as_str(), s));
        }
        // A rotor can reach past its region's halo; there it reads no water
        // (a bake refuses a wet one).
        let water = |p| grid.water_within(p);
        let flowing = Mesh {
            flow: Some(&water),
            ..Mesh::default()
        };
        let mesh = flowing.with_sites::<REFERENCE>(&mut members, None);
        let roofs = roof_ranges(&mesh);
        let Mesh {
            blocks,
            vertices,
            moving_vertices,
            indices,
            chunks,
            buildings,
            wet,
            wet_chunks,
            ..
        } = mesh;
        Self {
            terrain,
            roofs,
            stands: stands.map(|mut group| Stand::prepare(&mut group)),
            sites: Mesh {
                blocks,
                vertices,
                moving_vertices,
                indices,
                chunks,
                buildings,
                wet,
                wet_chunks,
                ..Default::default()
            },
        }
    }
}

#[test]
fn emission_cache_survives_refusal_but_not_new_lamps_or_a_renderer_reset() {
    // A packed prefix with no site pages makes the cache observable
    // without creating a device. Nothing in this test renders the marker.
    let cached = || Geometry {
        heights: [0.; 2],
        terrain: Default::default(),
        ribbons: Arc::new(Ribbons {
            auto: false,
            roads: BTreeMap::new(),
            plots: Vec::new(),
            can_pack: true,
            surface: Surface::Packed {
                base: Mesh::default(),
                terrain_bytes: 0,
            },
        }),
        sites: BTreeMap::new(),
        upload: StaticUpload::default(),
        disable_culling: false,
    };
    let mut s = crate::Session {
        world: super::tests::load("grade"),
        ..Default::default()
    };
    let both = include_str!("../../scenes/emission.json");
    s.load_emission_fixture(both).unwrap();
    s.emission.as_mut().unwrap().geometry = Some(cached());
    assert_eq!(
        s.load_wear_fixture_file("scenes/wear.json".as_ref())
            .unwrap_err(),
        super::MIXED_FIXTURES
    );
    assert!(
        s.emission.as_ref().unwrap().geometry.is_some(),
        "refused wear"
    );
    s.load_emission_fixture(both).unwrap();
    assert!(
        s.emission.as_ref().unwrap().geometry.is_some(),
        "same lamps"
    );
    // Change one selection bit at a time, keeping the very same sites.
    for next in [
        r#"{"lantern_caps":true,"door_glass":false}"#,
        both,
        r#"{"lantern_caps":false,"door_glass":true}"#,
    ] {
        s.load_emission_fixture(next).unwrap();
        let fixture = s.emission.as_mut().unwrap();
        assert!(fixture.geometry.is_none(), "new lamps: {next}");
        fixture.geometry = Some(cached());
    }
    s.reset_renderer();
    assert!(
        s.emission.as_ref().unwrap().geometry.is_none(),
        "renderer reset"
    );
}

#[test]
#[ignore = "exercise the moving bit in the real vertex shader; requires a wgpu adapter"]
fn daylight_emission_uses_the_low_byte_on_a_moving_quad() {
    let mut r = Renderer::new().unwrap();
    let mut g = r.upload(&World::default(), None).unwrap();
    let c = crate::Camera {
        size: [64; 2],
        ..Default::default()
    }
    .resolve()
    .unwrap();
    let target = r.target(c.size);
    let frame = super::Frame {
        light: crate::Environment::new(1320).unwrap().light(),
        ..Default::default()
    };
    // One black quad. Moving all four vertices sets first_moving to zero
    // so project() adds bit 8 to the finish, without changing its pigment.
    let mut draw = |finish, moving| {
        let mut mesh = Mesh::datum(None);
        for v in &mut mesh.vertices {
            v.paint = [0, 0, 0, finish];
        }
        mesh.moving_vertices = moving;
        Arc::get_mut(&mut g.ribbons).unwrap().surface = Surface::Separate {
            ground: Arc::new(r.page(mesh).unwrap()),
            roads: None,
        };
        r.draw(&g, c, &target, None, &frame);
        r.readback(&target.output).unwrap()
    };
    let red = (32 * 64 + 32) * 4;
    let lit = draw(131, 0);
    assert!(lit[red] > 180);
    assert!(lit == draw(131, 4), "moving bit suppressed emission");
    // Night mist lifts even a black quad, so compare with the still one,
    // and keep a quad that never emits well below the lit one.
    let dark = draw(0, 0);
    assert!(dark[red] < lit[red] / 2, "{} vs {}", dark[red], lit[red]);
    assert!(draw(0, 4) == dark, "moving bit alone emitted");
}

impl super::Emission {
    // The tags occupy existing site vertices. Keep one set of pages for this
    // fixture only, reusing exactly the viewer's edit and upload accounting.
    pub(crate) fn upload(
        &mut self,
        renderer: &Renderer,
        world: &World,
    ) -> Result<&Geometry, String> {
        let previous = self.geometry.as_ref();
        let next = renderer.upload_sites::<false>(
            world,
            previous,
            site_groups(world, previous),
            Some(self.lamps),
            0.,
        )?;
        Ok(self.geometry.insert(next))
    }
}

impl Renderer {
    pub(crate) fn upload(
        &self,
        world: &World,
        previous: Option<&Geometry>,
    ) -> Result<Geometry, String> {
        self.upload_at(world, previous, 0.)
    }

    /// Upload at a presentation time (render::MOTION_PERIOD wrapped), so
    /// that a rotor whose rate changes keeps the angle it has reached.
    pub(crate) fn upload_at(
        &self,
        world: &World,
        previous: Option<&Geometry>,
        clock: f32,
    ) -> Result<Geometry, String> {
        self.upload_sites::<false>(world, previous, site_groups(world, previous), None, clock)
    }

    #[cfg(test)]
    pub(super) fn upload_reference(&self, world: &World) -> Result<Geometry, String> {
        self.upload_sites::<true>(world, None, site_groups(world, None), None, 0.)
    }

    // The pre-instancing layout, for paired draws on
    // the same renderer. No copies path or detail toggle in the product.
    #[cfg(test)]
    pub(super) fn upload_copies(&self, world: &World) -> Result<Geometry, String> {
        let mut groups = Groups::new();
        let mut trees = BTreeMap::<_, Vec<_>>::new();
        for (id, site) in &world.sites {
            let side = if site.high_crown { 32. } else { 64. };
            let p = (site.center / side + 0.5).floor().as_ivec2();
            let cell = (Batch::Solid, p.y, p.x);
            let member = (id.as_str(), site);
            if site.high_crown {
                trees.entry(cell).or_default().push(member);
            } else {
                groups.entry((cell, 0)).or_default().push(member);
            }
        }
        for (cell, mut members) in trees {
            members.sort_by_key(|(_, s)| {
                let p = (s.center / 8.).floor().as_ivec2();
                (p.y, p.x)
            });
            for (i, chunk) in members.chunks(12).enumerate() {
                let mut group = chunk.to_vec();
                group.sort_by_key(|&(id, _)| id);
                groups.insert((cell, i + 1), group);
            }
        }
        self.upload_sites::<false>(world, None, groups, None, 0.)
    }

    fn surface(
        &self,
        world: &World,
        can_pack: bool,
        previous: Option<&Geometry>,
        upload: &mut StaticUpload,
    ) -> Result<Surface, String> {
        let snapshot = world.snapshot();
        let wear = self.wear_bytes != 0;
        if can_pack {
            let ground = Mesh::ground(world, wear);
            let terrain_bytes = ground.bytes();
            let base = ground
                .with_ribbons(&snapshot)
                .with_dressing(&crate::dressing::resident(&snapshot));
            if base.bytes() <= 64 * 1024 {
                debug_assert!(
                    base.sections.is_empty() && base.chunks.is_empty() && base.wet.is_empty()
                );
                let mut blocks = super::mesh::Blocks::default();
                blocks.placed = base.blocks.placed;
                blocks.placed_bounds = base.blocks.placed_bounds;
                return Ok(Surface::Packed {
                    base: Mesh {
                        vertices: base.vertices,
                        indices: base.indices,
                        blocks,
                        ..Mesh::default()
                    },
                    terrain_bytes,
                });
            }
        }
        let ground =
            if let Some(Surface::Separate { ground, .. }) = previous.map(|g| &g.ribbons.surface) {
                ground.clone()
            } else {
                let page = self.page(Mesh::ground(world, wear))?;
                upload.terrain_bytes = page.bytes();
                Arc::new(page)
            };
        let mesh = Mesh {
            wear: wear.then_some(0),
            ..Mesh::default()
        }
        .with_ribbons(&snapshot)
        .with_dressing(&crate::dressing::resident(&snapshot));
        let roads = (!mesh.indices.is_empty() || !mesh.blocks.placed.is_empty())
            .then(|| self.page(mesh))
            .transpose()?;
        upload.ribbon_bytes = roads.as_ref().map_or(0, Page::bytes);
        Ok(Surface::Separate { ground, roads })
    }

    fn upload_sites<const REFERENCE: bool>(
        &self,
        world: &World,
        previous: Option<&Geometry>,
        groups: Groups<'_>,
        lamps: Option<super::emission::Lamps>,
        clock: f32,
    ) -> Result<Geometry, String> {
        let mut upload = StaticUpload::default();
        let terrain = TerrainKey {
            relief: world.relief.as_ref().map(|f| (f.plan, f.fills.clone())),
            terrace: world.terrace,
            hydrology: world.hydrology,
            spans: (*world.spans).clone(),
            beds: world
                .roads
                .values()
                .filter(|r| r.shapes_ground())
                .cloned()
                .collect(),
        };
        // In a one-page village the two species draws would otherwise
        // cost more than all the plots. Fold the small plane/terrace and
        // paths into the plot draw. Keep relief patches and named spans
        // on a separate page with their culling and cutaway ranges.
        let can_pack = world.relief.is_none()
            && world.spans.is_empty()
            && groups.len() > 1
            && groups
                .keys()
                .filter(|((b, ..), _)| *b == Batch::Solid)
                .count()
                == 1;
        let same_ground = previous.filter(|g| g.terrain == terrain);
        let ribbons = if let Some(g) =
            same_ground.filter(|g| g.ribbons.can_pack == can_pack && g.ribbons.matches(world))
        {
            g.ribbons.clone()
        } else {
            upload.rerouted = true;
            let surface = self.surface(world, can_pack, same_ground, &mut upload)?;
            Arc::new(Ribbons {
                can_pack,
                auto: world.auto_roads,
                roads: world.roads.clone(),
                plots: Ribbons::plots(world).collect(),
                surface,
            })
        };

        let same_prefix = previous.is_some_and(|g| {
            Arc::ptr_eq(&g.ribbons, &ribbons)
                || matches!(
                    (&g.ribbons.surface, &ribbons.surface),
                    (Surface::Separate { .. }, Surface::Separate { .. })
                )
        });
        let mut sites = BTreeMap::new();
        for (key @ ((kind, ..), _), mut group) in groups {
            let old = previous
                .filter(|_| kind != Batch::Solid || same_prefix)
                .and_then(|g| g.sites.get(&key));
            let batch = if let Some(old) = old.filter(|s| s.matches(world, &group)) {
                old.clone()
            } else {
                let members = group
                    .iter()
                    .map(|&(id, s)| (id.to_owned(), s.model.clone()))
                    .collect();
                let rates = Sites::rates(world, &group);
                let mut prefix_bytes = 0;
                let water = |p| Some(world.water(p));
                let flowing = Mesh {
                    flow: Some(&water),
                    ..Mesh::default()
                };
                // The rotors this group drew before keep the angle reached.
                let before = previous
                    .and_then(|g| g.sites.get(&key))
                    .and_then(|s| s.page.blocks.as_deref()?.parts.as_ref())
                    .map_or(&[][..], |p| p.turning.as_slice());
                fn carry<'m>(
                    mut mesh: Mesh<'m>,
                    before: &[super::mesh::Placed],
                    clock: f32,
                ) -> Mesh<'m> {
                    super::mesh::carry(&mut mesh.blocks.placed, before, clock);
                    mesh
                }
                let page = match kind {
                    Batch::Solid => match &ribbons.surface {
                        Surface::Separate { .. } => self.page(carry(
                            flowing.with_sites::<REFERENCE>(&mut group, lamps),
                            before,
                            clock,
                        ))?,
                        Surface::Packed {
                            base,
                            terrain_bytes,
                        } => {
                            prefix_bytes = base.bytes();
                            upload.terrain_bytes = *terrain_bytes;
                            upload.ribbon_bytes = base.bytes() - terrain_bytes;
                            let mut mesh = Mesh {
                                vertices: base.vertices.clone(),
                                indices: base.indices.clone(),
                                ..flowing
                            };
                            // The yard props are the background's instances.
                            mesh.blocks.placed = base.blocks.placed.clone();
                            mesh.blocks.placed_bounds = base.blocks.placed_bounds.clone();
                            self.page(carry(
                                mesh.with_sites::<REFERENCE>(&mut group, lamps),
                                before,
                                clock,
                            ))?
                        }
                    },
                    Batch::Cap(_) => {
                        // One contiguous eye-only cut per cap, however many
                        // props it carries. The sun pass keeps the whole page.
                        let id = group[0].1.owner();
                        let mut mesh = carry(
                            flowing.with_sites::<REFERENCE>(&mut group, lamps),
                            before,
                            clock,
                        );
                        mesh.sections.push(super::mesh::Section {
                            id,
                            part: Part::Roof,
                            range: 0..mesh.indices.len(),
                        });
                        self.page(mesh)?
                    }
                    Batch::Stand { .. } => self.stand(Stand::prepare(&mut group))?,
                };
                upload.site_bytes += page.bytes() - prefix_bytes;
                upload.site_pages += 1;
                Arc::new(Sites {
                    members,
                    rates,
                    page,
                })
            };
            sites.insert(key, batch);
        }
        Ok(Geometry {
            heights: world.height_bounds(),
            terrain,
            ribbons,
            sites,
            upload,
            #[cfg(test)]
            disable_culling: false,
        })
    }

    // The Highlands pass stays at y=0. Only the small baked road network
    // and ground plane are always resident. No whole-world route query.
    // Native ribbons lie on relief; each region paints its own share.
    pub(crate) fn region_base(
        &self,
        roads: &[crate::Road],
        paths: &[Vec<DVec2>],
        fitted: impl Iterator<Item = [glam::Vec3; 3]>,
        wet_side: Option<u16>,
        bench: Option<crate::Bench>,
    ) -> Result<Vec<Page>, String> {
        let graded = roads
            .iter()
            .filter(|r| !matches!(r, crate::Road::Native { .. }))
            .map(|r| &r[..]);
        Ok(vec![
            self.page(Mesh::datum(wet_side))?,
            self.page(Mesh::default().ribbons_at(
                graded,
                paths.iter().map(Vec::as_slice),
                fitted,
                |p| bench.map_or(0., |b| b.elevation(p)),
            ))?,
        ])
    }

    /// One region's yard props, on their own page so that a road or
    /// site edit elsewhere can replace them without reloading the region.
    pub(crate) fn dressing_page(
        &self,
        props: &[crate::dressing::Placed],
    ) -> Result<Option<Page>, String> {
        if props.is_empty() {
            return Ok(None);
        }
        self.page(Mesh::default().with_dressing(props)).map(Some)
    }

    pub(crate) fn region_pages(
        &self,
        meshes: RegionMeshes,
    ) -> Result<(Vec<Page>, StaticUpload), String> {
        let mut pages = Vec::with_capacity(2);
        let mut upload = StaticUpload::default();
        // Pending water is drawn too, even on a page with nothing else.
        if !meshes.terrain.indices.is_empty() || !meshes.terrain.wet.is_empty() {
            let page = self.page(meshes.terrain)?;
            upload.terrain_bytes = page.bytes();
            pages.push(page);
        }
        // A page of part instances alone still draws them.
        if !meshes.sites.indices.is_empty()
            || !meshes.sites.wet.is_empty()
            || !meshes.sites.blocks.placed.is_empty()
        {
            let page = self.indexed_page(meshes.sites, meshes.roofs)?;
            upload.site_bytes = page.bytes();
            upload.site_pages = 1;
            pages.push(page);
        }
        for stand in meshes.stands {
            if !stand.trees.is_empty() {
                let page = self.stand(stand)?;
                upload.site_bytes += page.bytes();
                upload.site_pages += 1;
                pages.push(page);
            }
        }
        Ok((pages, upload))
    }

    fn stand(&self, stand: Stand) -> Result<Page, String> {
        let contents = bytemuck::cast_slice(&stand.trees);
        if contents.len() as u64 > self.device.limits().max_buffer_size {
            return Err("stand exceeds the device vertex buffer limit".into());
        }
        let fir = stand.trees[0].fir();
        debug_assert!(stand.trees.iter().all(|t| t.fir() == fir));
        #[cfg(test)]
        super::submitted_bytes(contents.len());
        Ok(Page {
            blocks: None,
            serial: next_serial(),
            vertices: self
                .device
                .create_buffer_init(&gpu::util::BufferInitDescriptor {
                    label: Some("tree poses"),
                    contents,
                    usage: gpu::BufferUsages::VERTEX,
                }),
            chunks: stand.chunks,
            water_run: 0..0,
            kind: Kind::Trees {
                fir,
                max_radius: stand
                    .trees
                    .iter()
                    .map(|tree| tree.detail_radius())
                    .fold(0., f32::max),
            },
            count: stand.trees.len() as u32,
            #[cfg(any(test, feature = "viewer"))]
            water: Water::default(),
        })
    }

    fn page(&self, mesh: Mesh<'_>) -> Result<Page, String> {
        let roofs = roof_ranges(&mesh);
        self.indexed_page(mesh, roofs)
    }

    fn indexed_page(
        &self,
        mut mesh: Mesh<'_>,
        roofs: BTreeMap<String, Range<u32>>,
    ) -> Result<Page, String> {
        mesh.close_water();
        let bytes = bytemuck::cast_slice(&mesh.vertices);
        let index_bytes = bytemuck::cast_slice(&mesh.indices);
        let poses = bytemuck::cast_slice(&mesh.blocks.poses);
        let placed: Vec<_> = mesh.blocks.placed.iter().map(|(_, p)| *p).collect();
        let instances: &[u8] = bytemuck::cast_slice(&placed);
        if bytes
            .len()
            .max(index_bytes.len())
            .max(poses.len())
            .max(instances.len()) as u64
            > self.device.limits().max_buffer_size
            || mesh.indices.len() > u32::MAX as usize
        {
            return Err("scene exceeds the device vertex or index buffer limit".into());
        }
        #[cfg(test)]
        super::submitted_bytes(bytes.len() + index_bytes.len() + poses.len() + instances.len());
        #[cfg(any(test, feature = "viewer"))]
        let water = Water::of(&mesh);
        let blocks = (!poses.is_empty() || !instances.is_empty()).then(|| {
            Box::new(BlockBatch {
                poses: self
                    .device
                    .create_buffer_init(&gpu::util::BufferInitDescriptor {
                        label: Some("building blocks"),
                        contents: poses,
                        usage: gpu::BufferUsages::VERTEX,
                    }),
                count: mesh.blocks.poses.len() as u32,
                parts: (!instances.is_empty()).then(|| {
                    let (chunks, parts) =
                        part_chunks(&mesh.blocks.placed, &mesh.blocks.placed_bounds);
                    PartBatch {
                        instances: self.device.create_buffer_init(
                            &gpu::util::BufferInitDescriptor {
                                label: Some("part placements"),
                                contents: instances,
                                usage: gpu::BufferUsages::VERTEX,
                            },
                        ),
                        chunks,
                        parts,
                        roofs: mesh.blocks.placed_roofs,
                        turning: mesh
                            .blocks
                            .placed
                            .iter()
                            .map(|(_, t)| *t)
                            .filter(super::mesh::Placed::turns)
                            .collect(),
                        moving: (0..)
                            .zip(&placed)
                            .filter_map(|(i, t)| t.moves().then_some(i))
                            .collect(),
                    }
                }),
                chunks: mesh.blocks.chunks,
                roofs: mesh.blocks.roofs,
            })
        });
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
            blocks,
            vertices,
            serial: next_serial(),
            #[cfg(any(test, feature = "viewer"))]
            water,
            count: mesh.indices.len() as u32,
            water_run: mesh.water,
            chunks: mesh.chunks,
            kind: Kind::Indexed {
                buildings: mesh.buildings,
                first_moving: mesh.vertices.len() as u32 - mesh.moving_vertices,
                indices,
                roofs,
            },
        })
    }
}
