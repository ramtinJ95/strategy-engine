use super::Worker;
use crate::{
    Camera, PlacedSite,
    dressing::Clearance,
    render::{Page, Scene, StaticUpload},
    terrain::Lattice,
};
use glam::DVec2;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const SIDE: i32 = crate::basis::REGION_SIDE;
pub(super) const PREFETCH_LIMIT: f32 = (2 * SIDE - 1) as f32;
pub(crate) const SURVEY_TILT: f32 = 60.;
/// Views up to this span keep their tilt and fit the two retained rings.
/// A wider one retains the ground it shows as well.
pub(crate) const SURVEY_NEAR_SPAN: f32 = 72.;
pub(super) type Key = [i32; 2];

pub(super) fn start(side: i32, [x, z]: Key) -> DVec2 {
    DVec2::new((x * SIDE - side / 2).into(), (z * SIDE - side / 2).into())
}

/// The ground a view needs: what it shows and what can shadow it under the
/// current light, within the two retained rings around the target or, for
/// a view wider than those, within the ground it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Area {
    pub(super) min: DVec2,
    pub(super) max: DVec2,
}

impl Area {
    pub(super) fn around(at: DVec2, [lo, hi]: [DVec2; 2]) -> Self {
        Self {
            min: at - lo,
            max: at + hi,
        }
    }

    pub(super) fn view(camera: Camera, window: &Window, sun: glam::Vec3) -> Self {
        let limit = DVec2::splat(Self::limit(camera, window));
        let at = DVec2::from(camera.target.map(f64::from));
        let reach = camera.region_reach(window.bounds, window.plot, sun);
        Self::around(at, reach.map(|r| r.as_dvec2().min(limit)))
    }

    /// How far a view may ask for ground. What the eye sees always fits; a
    /// long low-sun shadow is cut here.
    pub(super) fn limit(camera: Camera, window: &Window) -> f64 {
        let [lo, hi] = camera.region_reach(window.bounds, window.plot, glam::Vec3::Y);
        lo.max(hi).max_element().max(PREFETCH_LIMIT).into()
    }

    #[cfg(feature = "viewer")]
    pub(super) fn grow(self, by: f64) -> Self {
        Self {
            min: self.min - by,
            max: self.max + by,
        }
    }

    #[cfg(feature = "viewer")]
    pub(super) fn within(self, limit: Self) -> Self {
        Self {
            min: self.min.max(limit.min),
            max: self.max.min(limit.max),
        }
    }

    /// The first and last region keys this area touches, each region owning
    /// its half-open span. Requesting and drawing both use this one range,
    /// so a drawn region is always a requested one.
    pub(super) fn keys(self, side: i32) -> [Key; 2] {
        [owner(side, self.min), owner(side, self.max)]
    }

    pub(super) fn holds(self, side: i32, key: Key) -> bool {
        let [lo, hi] = self.keys(side);
        (0..2).all(|i| (lo[i]..=hi[i]).contains(&key[i]))
    }
}

// Generated scenery can extend onto the level ground just beyond the
// lattice. The nearest edge chunk owns those plots; queries stay in bounds.
pub(crate) fn owner(side: i32, at: DVec2) -> Key {
    at.to_array()
        .map(|n| ((n.floor() as i32 + side / 2) / SIDE).clamp(0, side / SIDE - 1))
}

pub(super) fn check_point(side: i32, p: DVec2) -> Result<(), &'static str> {
    if !p.is_finite() || p.abs().max_element() > f64::from(side / 2) {
        return Err("point outside baked terrain");
    }
    Ok(())
}

pub(super) struct Chunk {
    pub(super) grid: Lattice,
    pub(super) sites: BTreeMap<String, PlacedSite>,
}
pub(super) struct Resident {
    pub(super) chunk: Chunk,
    pub(super) pages: Vec<Page>,
    /// Yard props, derived from this region's sites and the current
    /// navigation, by id. Replaced on every navigation change.
    #[cfg(feature = "viewer")]
    pub(super) props: BTreeMap<String, PlacedSite>,
    pub(super) dressing: Option<Page>,
}

impl Resident {
    fn pages(&self) -> impl Iterator<Item = &Page> {
        self.pages.iter().chain(&self.dressing)
    }

    /// Everything that stands here: the package's sites and what is set out
    /// beside them.
    #[cfg(feature = "viewer")]
    pub(super) fn sites(&self) -> impl Iterator<Item = (&String, &PlacedSite)> {
        self.chunk.sites.iter().chain(&self.props)
    }

    #[cfg(feature = "viewer")]
    pub(super) fn site(&self, id: &str) -> Option<&PlacedSite> {
        (self.chunk.sites.get(id)).or_else(|| self.props.get(id))
    }
}

/// Every road, door path and doorstep a yard keeps clear of. Live navigation
/// carries the session's edits; a package without it keeps its baked lines.
pub(super) fn clearance<'a>(worker: &'a Worker, baked: &'a Baked) -> Clearance<'a> {
    if let Ok(nav) = worker.navigation() {
        return nav.clearance();
    }
    let mut clear = Clearance::default();
    let inputs = crate::network::Inputs {
        roads: baked.roads.clone(),
        terrace: None,
        spans: Vec::new(),
    };
    if let Ok(network) = crate::network::Network::build(&inputs, |id| id) {
        clear.junctions(&network.junctions());
    }
    for road in &baked.roads {
        clear.road(road);
    }
    for path in &baked.paths {
        clear.path(path);
    }
    worker.laid.light(&mut clear);
    clear
}

/// The package's own roads and door paths, as baked.
pub(super) struct Baked {
    pub(super) roads: Vec<crate::Road>,
    pub(super) paths: Vec<Vec<DVec2>>,
    pub(super) bench: Option<crate::Bench>,
}

impl Chunk {
    /// Everything set out in this region, with what `worker`'s layout says is
    /// broken of it.
    pub(super) fn props(&self, clear: &Clearance, worker: &Worker) -> BTreeMap<String, PlacedSite> {
        let whole = crate::dressing::Damage::new();
        let damage = worker.navigation().map_or(&whole, |nav| &nav.props);
        let props = crate::dressing::region_props(self.sites.iter(), &self.grid, clear, damage);
        props.into_iter().collect()
    }
}
pub(super) struct Window {
    pub(super) residents: BTreeMap<Key, Resident>,
    pub(super) fixed: Vec<Page>,
    /// Metres along one side of the package's land.
    pub(super) side: i32,
    pub(super) bounds: [f32; 2],
    /// The package's longest plot, which can straddle a region edge.
    pub(super) plot: f32,
    pub(super) upload: StaticUpload,
    /// Draw only regions the current view needs, so a retained region
    /// beyond a clipped shadow reach never makes the picture depend on
    /// where the camera has been.
    pub(super) shown: Option<BTreeSet<Key>>,
}

impl Window {
    /// The residents this view draws; picking sees exactly these too.
    pub(super) fn drawn(&self) -> impl Iterator<Item = &Resident> {
        self.residents
            .iter()
            .filter(|(key, _)| self.draws(**key))
            .map(|(_, r)| r)
    }

    pub(super) fn draws(&self, key: Key) -> bool {
        self.residents.contains_key(&key) && self.shown.as_ref().is_none_or(|s| s.contains(&key))
    }

    pub(super) fn bytes(&self) -> u64 {
        let residents = self.residents.values().flat_map(Resident::pages);
        self.fixed.iter().chain(residents).map(Page::bytes).sum()
    }
}

impl Scene for Window {
    fn pages(&self) -> impl Iterator<Item = &Page> {
        self.fixed
            .iter()
            .chain(self.drawn().flat_map(Resident::pages))
    }
    fn height_bounds(&self) -> [f32; 2] {
        self.bounds
    }
    fn land(&self) -> f32 {
        0.5 * self.side as f32
    }
    fn last_upload(&self) -> StaticUpload {
        self.upload
    }
    // Memory counts every resident page, drawn or not.
    fn sizes(&self) -> (u64, u64) {
        let residents = self.residents.values().flat_map(Resident::pages);
        self.fixed
            .iter()
            .chain(residents)
            .fold((0, 0), |(v, i), p| {
                (v + p.vertex_bytes(), i + p.index_bytes())
            })
    }
}
