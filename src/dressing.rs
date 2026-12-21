//! Yard dressing: kit props (assets/props.json) set out beside buildings.
//!
//! One rule places every prop. A building's yard groups take its walls in
//! turn: the door wall first, flanking the doorstep it must keep clear,
//! then the two side walls in seeded order, then the back. Each group
//! stands side by side just outside one wall,
//! inside the building's own setback, at the first position along the
//! wall where every prop clears every door apron, road and path ribbon,
//! the building's own projecting reach (loading canopy, wheel), anything
//! it builds outside its walls below prop height (a landing, an open door
//! leaf) and every other site. Props are dressing, not sites: nothing here is saved,
//! picked or routed around, and the same inputs always give the same yard.
use crate::geometry::Model;
use crate::kit::dressing::{DRESSING, Prim};
use crate::routes::{PATH_RADIUS, ROAD_RADIUS};
use crate::spatial::Bounds;
use crate::{Archetype, PlacedSite, Road, Side, Site, generate::Stream};
use glam::{DVec2, Vec3, Vec3Swizzles};

/// Between the wall and a prop's back, under the eaves. Posts, quoins and
/// plinths standing proud of the wall by less than this are the wall.
const GAP: f64 = 0.15;
/// Between neighbouring props in one group.
const SPACING: f64 = 0.1;
/// Beyond a ribbon's painted edge.
const MARGIN: f64 = 0.05;
/// How far a group shifts along the wall between tries.
const STEP: f64 = 0.25;
const SLOT: u32 = 0x5941_5244;
/// Flat ground paint (worn aprons, flagstones) lies below this lift.
const LIFT: f64 = 0.03;

/// One prop in the world: a kit part in a frame, as a shared-part
/// placement. Units are along the wall, up, and out from the wall.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Placed {
    pub part: &'static [Prim],
    pub center: Vec3,
    pub units: [Vec3; 3],
    pub half: Vec3,
    pub placed: [u8; 3],
}

/// Everything a prop must keep clear of besides its own building.
#[derive(Clone, Default)]
pub(crate) struct Clearance<'a> {
    /// Centre lines and the half-width of their painted ribbons.
    pub ribbons: Vec<(&'a [DVec2], f64)>,
    pub aprons: Vec<Bounds>,
    /// Every site's reserved footprint, by ID.
    pub sites: Vec<(&'a str, Bounds)>,
}

impl<'a> Clearance<'a> {
    pub(crate) fn road(&mut self, road: &'a Road) {
        let radius = match road {
            Road::Native { native_width, .. } => native_width * 0.5,
            _ => ROAD_RADIUS,
        };
        self.ribbons.push((road, radius));
    }

    pub(crate) fn path(&mut self, path: &'a [DVec2]) {
        self.ribbons.push((path, PATH_RADIUS));
    }

    pub(crate) fn site(&mut self, id: &'a str, site: &Site) {
        self.aprons.extend(site.door_apron());
        self.sites.push((id, site.padded(0.)));
    }

    fn clears(&self, id: &str, rect: Bounds) -> bool {
        self.aprons.iter().all(|a| !a.overlaps(rect))
            && self
                .sites
                .iter()
                .all(|(key, b)| *key == id || !b.overlaps(rect))
            && self.ribbons.iter().all(|(line, radius)| {
                let keep = rect.expanded(radius + MARGIN);
                match *line {
                    [only] => !keep.contains(*only),
                    _ => !line.windows(2).any(|p| keep.cuts(p[0], p[1])),
                }
            })
    }
}

/// The parts a building raises outside its own walls, up to the height of
/// the tallest prop: a landing, an open leaf, canopy posts, a wheel.
fn low_parts(site: &PlacedSite, floor: f32) -> Vec<Bounds> {
    let skin = site.parcel(GAP);
    let floor = f64::from(floor);
    let top = floor
        + DRESSING
            .props
            .values()
            .map(|i| f64::from(i.size[1]))
            .fold(0., f64::max);
    site.model
        .pieces
        .iter()
        .filter_map(|&(shape, _)| {
            let [lo, hi] = Model::footprint(std::iter::once(shape));
            let rect = Bounds {
                min: lo.xz(),
                max: hi.xz(),
            };
            let walled = rect.min.cmpge(skin.min).all() && rect.max.cmple(skin.max).all();
            (!walled && lo.y < top && hi.y > floor + LIFT).then_some(rect)
        })
        .collect()
}

/// Set out the yard of one building standing at `floor`.
pub(crate) fn yard(
    id: &str,
    site: &PlacedSite,
    floor: f32,
    clear: &Clearance,
    out: &mut Vec<Placed>,
) {
    let Some(door) = site.door else {
        return;
    };
    let archetype = site.construction.map_or(Archetype::House, |c| c.archetype);
    let Some(groups) = DRESSING.yards.get(&archetype) else {
        return;
    };
    let seed = site
        .asset_seed
        .unwrap_or_else(|| id.bytes().map(u32::from).sum());
    let mut roll = Stream::new(seed, SLOT);
    let band = site.setback();
    let own = site.padded(0.);
    let parts = low_parts(site, floor);
    // Clockwise from the door: front, the two flanks, then the back.
    let mut sides = [Side::North, Side::East, Side::South, Side::West];
    while sides[0] != door {
        sides.rotate_left(1);
    }
    if roll.pick(2) == 0 {
        sides.swap(1, 3);
    }
    sides.swap(2, 3);
    let mut sides = sides.into_iter();
    let mut taken: Vec<Bounds> = Vec::new();
    for group in groups {
        let items: Vec<_> = group.iter().map(|name| &DRESSING.props[name]).collect();
        let width = items.iter().map(|i| f64::from(i.size[0])).sum::<f64>()
            + SPACING * (items.len() - 1) as f64;
        for side in sides.by_ref() {
            let (normal, length) = match side {
                Side::North => (-DVec2::Y, site.size.x),
                Side::South => (DVec2::Y, site.size.x),
                Side::East => (DVec2::X, site.size.y),
                Side::West => (-DVec2::X, site.size.y),
            };
            let along = normal.perp();
            let wall = site.center + normal * (normal.abs().dot(site.size) * 0.5);
            let tries = ((length - width) / STEP).floor();
            let from_start = roll.pick(2) == 0;
            let found = (0..=tries.max(-1.) as i32).find_map(|k| {
                let shift = f64::from(k) * STEP;
                let mut s = if from_start {
                    -length * 0.5 + shift
                } else {
                    length * 0.5 - width - shift
                };
                let mut rects = Vec::with_capacity(items.len());
                for item in &items {
                    let [w, _, d] = item.size.map(f64::from);
                    let centre = wall + along * (s + w * 0.5) + normal * (GAP + d * 0.5);
                    let half = (along * w * 0.5 + normal * d * 0.5).abs();
                    let rect = Bounds {
                        min: centre - half,
                        max: centre + half,
                    };
                    let inside = rect.min.cmpge(band.min).all() && rect.max.cmple(band.max).all();
                    if !inside
                        || rect.overlaps(own)
                        || parts.iter().any(|p| p.overlaps(rect))
                        || taken.iter().any(|t| t.overlaps(rect))
                        || !clear.clears(id, rect)
                    {
                        return None;
                    }
                    rects.push((centre, rect));
                    s += w + SPACING;
                }
                Some(rects)
            });
            let Some(rects) = found else { continue };
            let units = [along, normal].map(|v| Vec3::new(v.x as f32, 0., v.y as f32));
            for (item, (centre, rect)) in items.iter().zip(rects) {
                let half = Vec3::from(item.size) * 0.5;
                out.push(Placed {
                    part: &DRESSING.parts[&item.part],
                    center: Vec3::new(centre.x as f32, floor + half.y, centre.y as f32),
                    units: [units[0], Vec3::Y, units[1]],
                    half,
                    placed: item.placed,
                });
                taken.push(rect);
            }
            break;
        }
    }
}

/// The resident world's yards, from the same snapshot that paints its
/// ribbons. Buildings standing on a span deck carry no yard; one under a
/// deck stands on the ground it is supported by.
pub(crate) fn resident(scene: &crate::Snapshot) -> Vec<Placed> {
    let world = scene.world;
    let mut clear = Clearance::default();
    for road in scene.roads() {
        clear.road(road);
    }
    for path in scene.paths.values().flatten() {
        clear.path(path);
    }
    for (id, site) in &world.sites {
        clear.site(id, site);
    }
    let mut out = Vec::new();
    for (id, site) in &world.sites {
        if site.owner() == crate::terrain::GROUND {
            let floor = site
                .support
                .as_ref()
                .map_or_else(|| world.surface(site.center).0, |s| s.elevation);
            let floor = floor as f32;
            yard(id, site, floor, &clear, &mut out);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Footprint of a placed prop on the ground.
    fn footprint(p: &Placed) -> Bounds {
        let reach = (p.units[0] * p.half.x + p.units[2] * p.half.z).abs();
        let [c, r] = [p.center, reach].map(|v| DVec2::new(f64::from(v.x), f64::from(v.z)));
        Bounds {
            min: c - r,
            max: c + r,
        }
    }

    // Exact distance from a segment to a rectangle, zero if they meet.
    fn distance(rect: Bounds, a: DVec2, b: DVec2) -> f64 {
        if rect.contains(a) || rect.contains(b) || rect.cuts(a, b) {
            return 0.;
        }
        let to_rect = |p: DVec2| (p.clamp(rect.min, rect.max) - p).length();
        let to_segment = |p: DVec2| {
            let t = ((p - a).dot(b - a) / (b - a).length_squared()).clamp(0., 1.);
            (a + (b - a) * t - p).length()
        };
        let corners = [
            rect.min,
            rect.max,
            DVec2::new(rect.min.x, rect.max.y),
            DVec2::new(rect.max.x, rect.min.y),
        ];
        corners
            .map(to_segment)
            .into_iter()
            .chain([to_rect(a), to_rect(b)])
            .fold(f64::INFINITY, f64::min)
    }

    #[test]
    fn every_workshop_yard_keeps_doors_and_worn_paths_clear() {
        let mut session = crate::Session::default();
        for line in include_str!("../scenes/terrace.jsonl").lines() {
            session
                .execute(serde_json::from_str(line).unwrap())
                .unwrap();
        }
        let world = &session.world;
        let scene = world.snapshot();
        let props = resident(&scene);
        // The bakery, watermill and store each set out at least one group.
        for id in ["bakery", "mill", "store"] {
            let band = world.sites[id].setback();
            assert!(
                props.iter().any(|p| band.contains(footprint(p).min)),
                "{id} has no yard"
            );
        }
        let ribbons = scene.roads().map(|r| (&r[..], ROAD_RADIUS)).chain(
            scene
                .paths
                .values()
                .flatten()
                .map(|p| (&p[..], PATH_RADIUS)),
        );
        let ribbons: Vec<_> = ribbons.collect();
        assert!(ribbons.len() > 3);
        for p in &props {
            let rect = footprint(p);
            for site in world.sites.values() {
                assert!(site.door_apron().is_none_or(|a| !a.overlaps(rect)));
                // Buildings, the wall line and its tower alike.
                assert!(!site.padded(0.).overlaps(rect));
            }
            for (line, radius) in &ribbons {
                for pair in line.windows(2) {
                    assert!(distance(rect, pair[0], pair[1]) > *radius, "{rect:?}");
                }
            }
        }
    }
}
