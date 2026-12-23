//! Yard dressing: kit props (assets/props.json) set out beside buildings.
//!
//! One rule places every prop. A building's yard groups take its walls in
//! turn: the door wall first, flanking the doorstep it must keep clear,
//! then the two side walls in seeded order, then the back. Each group
//! stands side by side just outside one wall,
//! inside the building's own setback, at the first position along the
//! wall where every prop clears every door apron and leaf swing, road and
//! path ribbon, the building's own projecting reach (loading canopy,
//! wheel), anything it builds outside its walls below prop height (a
//! landing) and every other site. Props are dressing, not sites: nothing
//! here is saved, picked or routed around, and the same inputs always give
//! the same yard, however far its doors stand open.
//!
//! Commons (a well) stand on open ground at street junctions, one per
//! junction, by a second rule that reads only the streets, the sites
//! and the water of the region holding the junction. See [`commons`].
use crate::geometry::Model;
use crate::kit::dressing::{DRESSING, Prop};
use crate::kit::parts::PartId;
use crate::kit::vehicles::VEHICLES;
use crate::routes::Ribbon;
use crate::routes::{PATH_RADIUS, ROAD_RADIUS, SETBACK};
use crate::spatial::{Bounds, Rect};
use crate::{Archetype, PlacedSite, Road, Side, Site, generate::Stream};
use glam::{DVec2, Vec3, Vec3Swizzles};
use std::borrow::Cow;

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
/// Rubble that comes to lie on a prop this high up buries it.
const BURIED: f32 = 0.3;
/// Flat ground paint (worn aprons, flagstones) lies below this lift.
const LIFT: f64 = 0.03;
/// An outward leaf is at most 1.6 * 0.68 m wide, hinged at one jamb, so at
/// any angle it stays within this half-width of the doorway's centre line
/// and twice this out from the wall. Fitted leaves swing inward.
const SWING: f64 = 0.65;
/// Junctions nearer than this to one already holding a common get none.
const APART: f64 = 40.;
/// How far out from its junction a common may stand, in [`STEP`]s.
const REACH: f64 = 8.;
const COMMON_SLOT: u32 = 0x434f_4d4d;
/// A common keeps this far from any water.
const SHORE: f64 = 1.;
/// A common keeps this far inside its junction's region: no site owned
/// by a neighbour region reaches further in with its setback, so the
/// region holding the junction decides the common alone.
const SEAM: f64 = crate::MAX_BAKED_PARCEL * 0.5 + SETBACK;

/// One prop in the world: a kit part in a frame, as a shared-part
/// placement. Units are along the wall, up, and out from the wall.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Placed {
    pub part: PartId,
    pub center: Vec3,
    pub units: [Vec3; 3],
    pub half: Vec3,
    pub placed: [u8; 3],
}

/// Everything a prop must keep clear of besides its own building: the
/// ground that is painted, built or driven on.
#[derive(Clone, Default)]
pub(crate) struct Clearance<'a> {
    /// Centre lines and the half-width each keeps clear.
    pub ribbons: Vec<(Cow<'a, [DVec2]>, f64)>,
    /// Doorsteps, leaf swings, span shoulders and stairs.
    pub reserved: Vec<Rect>,
    /// Every site's reserved footprint, by ID.
    pub sites: Vec<(&'a str, Rect)>,
    /// Street junctions that may each hold a common, in position order.
    pub junctions: Vec<DVec2>,
    /// Feet of the lamps on every crossing, and the prop each is.
    lamps: Vec<(glam::DVec3, &'static Prop)>,
}

impl<'a> Clearance<'a> {
    /// A road's painted ribbon. Where its kind takes a vehicle, also that
    /// vehicle's width along every segment, run on straight past both of
    /// its ends by the vehicle's ground reach: a trip may join the road at
    /// any vertex, with the vehicle hitched straight behind its puller.
    pub(crate) fn road(&mut self, road: &'a Road) {
        let (radius, kind) = match *road {
            Road::Native {
                native_width,
                cart,
                earthwork,
                ref deck,
                ..
            } => (
                // A bed's whole level formation and a deck's kerbs are kept
                // clear, not just the paint.
                earthwork
                    .map_or(native_width * 0.5, |bed| bed.level(native_width))
                    .max(deck.as_ref().map_or(0., |d| d.half(native_width))),
                if cart { Ribbon::Cart } else { Ribbon::Native },
            ),
            _ => (road.radius(), Ribbon::Graded),
        };
        let line: &[DVec2] = road;
        let vehicle = VEHICLES.on(kind).filter(|_| line.len() > 1);
        let Some((_, vehicle)) = vehicle else {
            self.ribbons.push((Cow::Borrowed(line), radius));
            return;
        };
        self.ribbons.push((Cow::Borrowed(line), radius));
        let width = radius.max(vehicle.half_width);
        for pair in line.windows(2) {
            let run = (pair[1] - pair[0]).normalize_or_zero() * vehicle.radius;
            let reach = vec![pair[0] - run, pair[1] + run];
            self.ribbons.push((Cow::Owned(reach), width));
        }
    }

    /// Every junction of a street network, less any within [`APART`] of
    /// one taken before it. This reads the streets alone, so every region
    /// of a package takes the same junctions.
    pub(crate) fn junctions(&mut self, network: &crate::network::Network) {
        for at in network.junctions() {
            if self.junctions.iter().all(|j| j.distance(at) >= APART) {
                self.junctions.push(at);
            }
        }
    }

    /// The lamps at the corners of each deck or flight whose kit has them.
    pub(crate) fn decks(&mut self, decks: &[crate::terrain::Deck]) {
        for deck in decks {
            if let Some(name) = &deck.kit().lamp {
                let prop = &DRESSING.props[name];
                let inset = f64::from(prop.size[0]);
                self.lamps
                    .extend(deck.corners(inset).map(|foot| (foot, prop)));
            }
        }
    }

    pub(crate) fn path(&mut self, path: &'a [DVec2]) {
        self.ribbons.push((Cow::Borrowed(path), PATH_RADIUS));
    }

    /// A doorstep and its leaf's swing, from the door's entrance line.
    pub(crate) fn door(&mut self, line: (DVec2, DVec2)) {
        self.reserved.push(crate::routes::apron(line));
        self.reserved.push(swing(line));
    }

    /// A span's ground street, painted under it, its shoulders and stairs.
    pub(crate) fn span(&mut self, span: crate::Span, links: &'a crate::Crossing) {
        self.ribbons
            .push((Cow::Borrowed(&links.ground[..]), ROAD_RADIUS));
        self.reserved
            .extend(span.shoulders().into_iter().map(Rect::from));
        if let Some(flight) = span.flight() {
            self.flight(flight);
        }
    }

    /// A flight's treads and the street painted from each end to its
    /// landing disc.
    pub(crate) fn flight(&mut self, flight: crate::terrain::Flight) {
        self.reserved.push(flight.bounds(0.).into());
        let [top, bottom] = flight.landings();
        for (landing, end) in [(top, flight.edge_z), (bottom, flight.toe())] {
            let end = DVec2::new(flight.stair_x, end);
            self.ribbons
                .push((Cow::Owned(vec![landing, end]), ROAD_RADIUS));
        }
    }

    pub(crate) fn site(&mut self, id: &'a str, site: &Site) {
        if let Some(line) = site.entrance() {
            self.door(line);
        }
        self.sites.push((id, site.padded(0.)));
    }

    fn clears(&self, id: &str, rect: impl Into<Rect>) -> bool {
        let rect = rect.into();
        self.reserved.iter().all(|a| !a.overlaps(rect))
            && self
                .sites
                .iter()
                .all(|(key, b)| *key == id || !b.overlaps(rect))
            && self.ribbons.iter().all(|(line, radius)| {
                let keep = rect.expanded(radius + MARGIN);
                match &line[..] {
                    [only] => !keep.contains(*only),
                    _ => !line.windows(2).any(|p| keep.cuts(p[0], p[1])),
                }
            })
    }
}

/// The reach of a door leaf at every angle, so that a yard never depends
/// on how far a door stands open.
fn swing((door, start): (DVec2, DVec2)) -> Rect {
    let out = (start - door).normalize() * (SWING - 0.05);
    Rect::strip(door, door + out, 0.).expanded(SWING)
}

/// The parts a building raises outside its own walls, up to the height of
/// the tallest prop its yard may hold: a landing, canopy posts, a wheel, low
/// eaves. Each keeps its height above the floor, so that only taller props
/// avoid it.
/// Door leaves are left to [`swing`]. All lie in the plot's own frame.
fn low_parts(site: &PlacedSite, floor: f32) -> Vec<(Bounds, f64)> {
    let floor = f64::from(floor);
    let props = DRESSING.yards.get(&site.role()).into_iter().flatten();
    let tall = props
        .flatten()
        .map(|name| f64::from(DRESSING.props[name].size[1]));
    let top = floor + tall.fold(0., f64::max);
    // A yard is laid out once, for the whole building: what breaks later
    // moves nothing beside it.
    let model = if site.broken.is_empty() {
        site.model.clone()
    } else {
        Model::build("", &site.mended(), floor as f32, 0.).into()
    };
    model
        .outside(site.parcel(GAP), &[crate::Part::Door])
        .filter(|[lo, hi]| lo.y < top && hi.y > floor + LIFT)
        .map(|[lo, hi]| {
            let plan = Bounds {
                min: lo.xz(),
                max: hi.xz(),
            };
            (plan, lo.y - floor)
        })
        .collect()
}

/// Where a broken building's rubble lies high enough to bury a prop.
fn heaps(site: &PlacedSite, floor: f32) -> Vec<DVec2> {
    let model = &site.model;
    let heaps = (model.sections.iter()).filter(|s| s.part == crate::Part::Rubble);
    heaps
        .flat_map(|s| &model.pieces[s.range.clone()])
        .map(|&(shape, _)| Model::extent(std::iter::once(shape)))
        .filter(|[_, hi]| hi.y > f64::from(floor + BURIED))
        .map(|[lo, hi]| (lo.xz() + hi.xz()) * 0.5)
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
    let archetype = site.role();
    let Some(groups) = DRESSING.yards.get(&archetype) else {
        return;
    };
    let mut roll = Stream::new(seed(id, site), SLOT);
    // Set out in the upright plot and turned with it.
    let frame = site.frame();
    let band = site.setback().local;
    let own = site.padded(0.).local;
    let parts = low_parts(site, floor);
    let heaps = heaps(site, floor);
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
                    let [w, h, d] = item.size.map(f64::from);
                    let centre = wall + along * (s + w * 0.5) + normal * (GAP + d * 0.5);
                    let half = (along * w * 0.5 + normal * d * 0.5).abs();
                    let rect = Bounds {
                        min: centre - half,
                        max: centre + half,
                    };
                    let inside = rect.min.cmpge(band.min).all() && rect.max.cmple(band.max).all();
                    if !inside
                        || rect.overlaps(own)
                        || parts.iter().any(|(p, low)| *low < h && p.overlaps(rect))
                        || taken.iter().any(|t| t.overlaps(rect))
                        || !clear.clears(id, Rect { frame, local: rect })
                    {
                        return None;
                    }
                    rects.push((centre, rect));
                    s += w + SPACING;
                }
                Some(rects)
            });
            let Some(rects) = found else { continue };
            let units = [along, normal].map(|v| {
                let v = frame.turn(v);
                Vec3::new(v.x as f32, 0., v.y as f32)
            });
            for (item, (centre, rect)) in items.iter().zip(rects) {
                taken.push(rect);
                let lies = Rect { frame, local: rect };
                if heaps.iter().any(|at| lies.contains(*at)) {
                    continue;
                }
                let centre = frame.world(centre);
                let half = Vec3::from(item.size) * 0.5;
                out.push(Placed {
                    part: item.part,
                    center: Vec3::new(centre.x as f32, floor + half.y, centre.y as f32),
                    units: [units[0], Vec3::Y, units[1]],
                    half,
                    placed: item.placed,
                });
            }
            break;
        }
    }
}

/// The square region of streamed terrain holding a point.
pub(crate) fn region(at: DVec2) -> Bounds {
    let side = f64::from(crate::regions::SIDE);
    let min = (at / side).floor() * side;
    Bounds {
        min,
        max: min + side,
    }
}

/// Set out a common at each junction whose region `holds`, on open
/// ground beside it: clear of every street, doorstep and site setback
/// (trees and rocks included), [`SHORE`] from water and [`SEAM`] inside
/// the junction's region. Its seed picks the prop and the first of eight
/// directions to try; each steps out from the junction until it fits.
pub(crate) fn commons(
    clear: &Clearance,
    grid: Option<&crate::terrain::Lattice>,
    holds: impl Fn(DVec2) -> bool,
    floor: impl Fn(DVec2) -> f32,
    out: &mut Vec<Placed>,
) {
    let names = &DRESSING.commons;
    for &at in clear.junctions.iter().filter(|at| holds(**at)) {
        let [x, z] = (at * 1e3).round().as_i64vec2().to_array();
        let mut roll = Stream::new(x as u32 ^ (z as u32).rotate_left(16), COMMON_SLOT);
        let Some(name) = names.get(roll.pick(names.len() as u32) as usize) else {
            return;
        };
        let item = &DRESSING.props[name];
        let half = DVec2::new(f64::from(item.size[0]), f64::from(item.size[2])) * 0.5;
        let room = region(at).expanded(-SEAM);
        let first = roll.pick(8);
        let fits = |c: DVec2| {
            let rect = Bounds {
                min: c - half,
                max: c + half,
            };
            rect.min.cmpge(room.min).all()
                && rect.max.cmple(room.max).all()
                && clear.clears("", rect)
                && clear
                    .sites
                    .iter()
                    .all(|(_, b)| !b.expanded(SETBACK).overlaps(rect))
                && !grid.is_some_and(|g| g.wet_footprint(c, c, (half + SHORE) * 2.))
        };
        let found = (0..8)
            .flat_map(|k| {
                let turn = f64::from((first + k) % 8) * std::f64::consts::FRAC_PI_4;
                let dir = DVec2::from_angle(turn);
                (1..=(REACH / STEP) as u32).map(move |s| at + dir * (f64::from(s) * STEP))
            })
            .find(|c| fits(*c));
        if let Some(c) = found {
            let half = Vec3::from(item.size) * 0.5;
            out.push(Placed {
                part: item.part,
                center: Vec3::new(c.x as f32, floor(c) + half.y, c.y as f32),
                units: [Vec3::X, Vec3::Y, Vec3::Z],
                half,
                placed: item.placed,
            });
        }
    }
}

/// Stand the crossings' lamps whose feet the caller holds.
pub(crate) fn lamps(clear: &Clearance, holds: impl Fn(DVec2) -> bool, out: &mut Vec<Placed>) {
    for (foot, item) in clear.lamps.iter().filter(|(foot, _)| holds(foot.xz())) {
        let half = Vec3::from(item.size) * 0.5;
        out.push(Placed {
            part: item.part,
            center: foot.as_vec3() + Vec3::Y * half.y,
            units: [Vec3::X, Vec3::Y, Vec3::Z],
            half,
            placed: item.placed,
        });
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
    for (id, links) in &scene.crossings {
        clear.span(world.spans[*id], links);
    }
    if let Some(terrace) = world.terrace {
        clear.flight(terrace.flight());
    }
    if let Some(field) = &world.relief {
        clear.decks(&field.decks);
    }
    for (id, site) in &world.sites {
        clear.site(id, site);
    }
    let inputs = crate::network::Inputs::from(scene);
    if let Ok(network) = crate::network::Network::build(&inputs, |id| id) {
        clear.junctions(&network);
    }
    let mut out = Vec::new();
    for (id, site) in &world.sites {
        if let Some(floor) = floor(world, site) {
            yard(id, site, floor, &clear, &mut out);
        }
    }
    let grid = world.relief.as_ref().map(|f| &*f.grid);
    commons(
        &clear,
        grid,
        |_| true,
        |c| world.surface(c).0 as f32,
        &mut out,
    );
    lamps(&clear, |_| true, &mut out);
    out
}

/// The ground a building's yard stands on; none for one on a span deck.
fn floor(world: &crate::World, site: &PlacedSite) -> Option<f32> {
    (site.owner() == crate::terrain::GROUND).then(|| {
        let floor = site
            .support
            .as_ref()
            .map_or_else(|| world.surface(site.center).0, |s| s.elevation);
        floor as f32
    })
}

/// What one building's yard reads besides the plots and ribbons around
/// it: its archetype, its seed, the low parts it builds outside its walls
/// and what of it broke. A cache keyed on this and the plots re-dresses exactly when
/// the yard could move, and not on a tree edit or a repaint.
pub(crate) type YardKey = (Archetype, u32, Vec<(Bounds, f64)>, Vec<String>);

pub(crate) fn yard_key(world: &crate::World, id: &str, site: &PlacedSite) -> Option<YardKey> {
    site.door?;
    let floor = floor(world, site)?;
    let archetype = site.role();
    let parts = low_parts(site, floor);
    Some((archetype, seed(id, site), parts, site.broken.clone()))
}

/// A yard's seed: the asset's, or one from its ID for an unseeded site.
fn seed(id: &str, site: &Site) -> u32 {
    site.asset_seed
        .unwrap_or_else(|| id.bytes().map(u32::from).sum())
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

    fn run(lines: &str) -> crate::Session {
        let mut session = crate::Session::default();
        for line in lines.lines() {
            session
                .execute(serde_json::from_str(line).unwrap())
                .unwrap();
        }
        session
    }

    // Every prop clears every apron, ribbon (exact segment distance), span
    // street, shoulder, flight and painted landing, and site.
    fn clear_yards(world: &crate::World) -> Vec<Placed> {
        let scene = world.snapshot();
        let props = resident(&scene);
        let ribbons = scene.roads().map(|r| (r.to_vec(), ROAD_RADIUS));
        let paths = scene.paths.values().flatten();
        let streets = scene
            .crossings
            .values()
            .map(|c| (c.ground.to_vec(), ROAD_RADIUS));
        let mut ribbons: Vec<_> = (ribbons.chain(streets))
            .chain(paths.map(|p| (p.to_vec(), PATH_RADIUS)))
            .collect();
        let mut solid: Vec<_> = world.spans.values().flat_map(|s| s.shoulders()).collect();
        let flights = world.spans.values().filter_map(|s| s.flight());
        for f in flights.chain(world.terrace.map(crate::Terrace::flight)) {
            solid.push(f.bounds(0.));
            let [top, bottom] = f.landings();
            for (landing, end) in [(top, f.edge_z), (bottom, f.toe())] {
                ribbons.push((vec![landing, DVec2::new(f.stair_x, end)], ROAD_RADIUS));
            }
        }
        for p in &props {
            let rect = footprint(p);
            for site in world.sites.values() {
                assert!(site.door_apron().is_none_or(|a| !a.overlaps(rect)));
                // Buildings, the wall line and its tower alike.
                assert!(!site.padded(0.).overlaps(rect));
            }
            assert!(solid.iter().all(|b| !b.overlaps(rect)), "{rect:?}");
            for (line, radius) in &ribbons {
                for pair in line.windows(2) {
                    assert!(distance(rect, pair[0], pair[1]) > *radius, "{rect:?}");
                }
            }
        }
        props
    }

    #[test]
    fn every_workshop_yard_keeps_doors_and_worn_paths_clear() {
        let session = run(include_str!("../scenes/terrace.jsonl"));
        let world = &session.world;
        let props = clear_yards(world);
        // The bakery, watermill and store each set out at least one group.
        for id in ["bakery", "mill", "store"] {
            let band = world.sites[id].setback();
            assert!(
                props.iter().any(|p| band.contains(footprint(p).min)),
                "{id} has no yard"
            );
        }
        // A house in an underpass keeps the street painted through it clear.
        let span =
            r#"{"center":[0,0],"size":[48,20],"height":7,"clear_height":6,"opening_width":24}"#;
        let house = r#"{"center":[4.5,0],"size":[6,6],"door":"north","wall_height":2.8,"roof_rise":0.8,"level":"ground","asset_seed":1}"#;
        let map = format!(
            r#"{{"op":"map","plan":{{"spans":{{"pass":{span}}},"sites":{{"low":{house}}}}}}}"#
        );
        assert!(!clear_yards(&run(&map).world).is_empty());
        // So does one beside the landing painted at the foot of its stairs.
        let span = r#"{"center":[0,0],"size":[48,20],"height":7,"clear_height":6,"opening_width":24,"stair_x":16}"#;
        let house = r#"{"center":[17.32,34.6],"size":[6,6],"door":"north","asset_seed":1,"disconnected":true}"#;
        let map = format!(
            r#"{{"op":"map","plan":{{"spans":{{"pass":{span}}},"sites":{{"low":{house}}}}}}}"#
        );
        assert!(!clear_yards(&run(&map).world).is_empty());
        // A cart may join a bending cart road at its corner, hitched straight
        // behind its puller: its shafts reach back past the corner, beyond
        // the painted ribbon.
        let (_, cart) = VEHICLES.on(Ribbon::Cart).unwrap();
        let road = Road::Native {
            native_width: 1.,
            cart: true,
            points: vec![DVec2::new(0., -8.), DVec2::ZERO, DVec2::new(8., 0.)],
            earthwork: None,
            deck: None,
        };
        let mut clear = Clearance::default();
        clear.road(&road);
        let shafts = DVec2::new(0.05 - cart.radius, cart.half_width - 0.1);
        let rect = Bounds {
            min: shafts,
            max: shafts + 0.05,
        };
        assert!(!clear.clears("", rect));
        // The renderer keys yards without door angles: a plain hut's leaf
        // swings out, and opening it wide must not move its yard.
        let keys = [0., 90.].map(|angle| {
            let mut hut = Site::new([0., 0.], [6., 6.], Some(Side::South));
            hut.door_angle = Some(angle);
            let mut world = crate::World::default();
            world.place("hut".into(), hut).unwrap();
            yard_key(&world, "hut", &world.sites["hut"])
        });
        assert!(keys[0].is_some());
        assert_eq!(keys[0], keys[1]);
    }

    #[test]
    fn short_props_stand_under_eaves_they_clear() {
        // A tall house's joined side wing hangs its eaves 2.2 m up, over
        // the strip a barrel would stand on: the barrel stays, and no prop
        // reaches up into anything it stands under.
        let house = r#"{"center":[0,0],"size":[10,4],"door":"north","wall_height":5.16,"roof_rise":3,"construction":{"archetype":"house","roof":"gable","front_bay":"window","side_bay":"window","plaster":"lime","tile":"clay","wings":[{"plan":"joined","side":"left","offset":0.5,"width":3,"depth":3}]}}"#;
        let map = format!(r#"{{"op":"map","plan":{{"sites":{{"supply":{house}}}}}}}"#);
        let session = run(&map);
        let world = &session.world;
        let site = &world.sites["supply"];
        let floor = floor(world, site).unwrap();
        // Everything the house hangs out below its main eaves.
        let base = f64::from(floor);
        let parts: Vec<_> = (site.model)
            .outside(site.parcel(GAP), &[crate::Part::Door])
            .filter(|[lo, hi]| hi.y > base + LIFT && lo.y < base + 3.)
            .map(|[lo, hi]| {
                let plan = Bounds {
                    min: lo.xz(),
                    max: hi.xz(),
                };
                (plan, lo.y - base)
            })
            .collect();
        let props = resident(&world.snapshot());
        let mut sheltered = 0;
        for p in &props {
            let top = f64::from(p.center.y + p.half.y - floor);
            for (part, low) in &parts {
                if part.overlaps(footprint(p)) {
                    assert!(*low >= top, "{:?} reaches into a part {low} m up", p.part);
                    sheltered += 1;
                }
            }
        }
        assert!(sheltered > 0, "no prop stands under the wing's eaves");
    }

    #[test]
    fn street_junctions_hold_wells_on_dry_open_ground() {
        let session = run(include_str!("../scenes/readiness.jsonl"));
        let world = &session.world;
        let props = clear_yards(world);
        let well = DRESSING.props["well"].part;
        let wells: Vec<_> = props.iter().filter(|p| p.part == well).collect();
        let scene = world.snapshot();
        let inputs = crate::network::Inputs::from(&scene);
        let junctions = crate::network::Network::build(&inputs, |id| id)
            .unwrap()
            .junctions();
        let grid = &world.relief.as_ref().unwrap().grid;
        assert!(wells.len() >= 3, "{}", wells.len());
        for p in wells {
            let rect = footprint(p);
            let mid = (rect.min + rect.max) * 0.5;
            let at = junctions.iter().find(|j| j.distance(mid) <= REACH).unwrap();
            // Inside its junction's region, clear of every tree, rock and
            // building setback and of the water.
            assert!(region(*at).expanded(-SEAM).contains(rect.min));
            assert!(region(*at).expanded(-SEAM).contains(rect.max));
            for site in world.sites.values() {
                assert!(!site.setback().overlaps(rect));
            }
            assert!(!grid.wet_footprint(mid, mid, rect.max - rect.min));
        }
    }
}
