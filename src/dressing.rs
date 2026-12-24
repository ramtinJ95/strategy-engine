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
//! landing) and every other site. A prop that hangs on its wall follows the
//! same rule with the ground below it, and leaves the wall to the next group.
//! What falls of a prop stays in its room: its plot and what is free around
//! it. No place is ever kept: the same inputs always
//! give the same yard, however far its doors stand open, and carriers need
//! no way around it, since it keeps clear of every way they take.
//!
//! Commons (a well) stand on open ground at street junctions, one per
//! junction, by a second rule that reads only the streets, the sites
//! and the water of the region holding the junction. See [`commons`].
use crate::geometry::Model;
use crate::kit::dressing::{DRESSING, KitProp};
use crate::kit::vehicles::VEHICLES;
use crate::routes::Ribbon;
use crate::routes::{PATH_RADIUS, ROAD_RADIUS, SETBACK};
use crate::spatial::{Bounds, Rect};
use crate::support::WALL;
use crate::{Archetype, PlacedSite, Road, Side, Site, generate::Stream};
use glam::{DVec2, Vec3Swizzles};
use std::{borrow::Cow, collections::BTreeMap};

/// Between the wall and a prop's back, under the eaves. Posts, quoins and
/// plinths standing proud of the wall by less than this are the wall.
const GAP: f64 = 0.15;
/// Behind a prop that hangs on the wall.
const FLUSH: f64 = 0.01;
/// Between neighbouring props in one group.
const SPACING: f64 = 0.1;
/// Beyond a ribbon's painted edge.
const MARGIN: f64 = 0.05;
/// The room for what falls of a prop grows in steps of this, in centimetres.
const ROOM_STEP: i8 = 10;
/// How many of them it may take on each side.
const ROOM_STEPS: usize = 5;
/// What a building raises this high or higher over the ground beside a prop
/// is out of the way of what falls there.
const FALLEN: f64 = 0.5;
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
/// What the ids of commons begin with, in place of a building's.
const COMMONS: &str = "commons";
/// How far out from its junction a common may stand, in [`STEP`]s.
const REACH: f64 = 8.;
const COMMON_SLOT: u32 = 0x434f_4d4d;
/// A common keeps this far from any water.
const SHORE: f64 = 1.;
/// A common keeps this far inside its junction's region: no site owned
/// by a neighbour region reaches further in with its setback, so the
/// region holding the junction decides the common alone. No yard reaches
/// further out of its building's region either.
pub(crate) const SEAM: f64 = crate::MAX_BAKED_PARCEL * 0.5 + SETBACK;

/// What is broken of every prop, by its id: its building's and its own name
/// in the kit, as `store/stall`. A yard laid out anew keeps it.
pub(crate) type Damage = BTreeMap<String, Vec<String>>;

/// A prop where it stands: a site like any other to look at, bump into or
/// break, whose place is worked out and never kept.
pub(crate) type Placed = (String, PlacedSite);

/// Whether an id names a prop: no plan may use its slash.
pub(crate) fn is_prop(id: &str) -> bool {
    id.contains('/')
}

/// The building whose yard a prop is in; none for a common. An id with no
/// host names no prop.
pub(crate) fn host(id: &str) -> Option<&str> {
    let (host, _) = id.split_once('/')?;
    (host != COMMONS).then_some(host)
}

pub(crate) fn unknown(id: &str) -> String {
    format!("nothing is set out as {id}")
}

/// Check the damage of a plan against the kit. Whether the prop is set out
/// depends on all that is around it, and may change back.
pub(crate) fn validate(id: &str, broken: &[String]) -> Result<(), String> {
    let (_, name) = id.split_once('/').ok_or_else(|| unknown(id))?;
    let kind = match host(id) {
        // The second of its kind in a yard has a number.
        Some(_) => name.split('-').next(),
        None => (DRESSING.props.keys())
            .find(|kind| {
                name.strip_prefix(&***kind)
                    .is_some_and(|at| at.starts_with('_'))
            })
            .map(String::as_str),
    };
    let kind = kind.filter(|kind| DRESSING.props.contains_key(*kind));
    let prop = KitProp::find(kind.ok_or_else(|| unknown(id))?);
    let site = plan(prop, DVec2::ZERO, 0., broken.to_vec());
    site.validate_damage().map_err(|e| format!("{id}: {e}"))
}

/// Break one part of a prop. Returns what comes down with it, and all that
/// is then broken of it.
pub(crate) fn break_part(prop: &Site, part: &str) -> Result<(Vec<String>, Vec<String>), String> {
    let mut prop = prop.clone();
    let dropped = prop.break_part(part)?;
    // The wall it hangs on is not its own to lose.
    prop.broken.retain(|name| name != WALL);
    Ok((dropped, prop.broken))
}

/// What comes down in the yard of `host` as it goes from one state of its
/// damage to the next: the parts of props that hung on a wall it lost, as
/// `sign/board`.
pub(crate) fn dropped<'p>(
    host: &str,
    [was, now]: [&Site; 2],
    yard: impl Iterator<Item = (&'p String, &'p PlacedSite)>,
) -> Vec<String> {
    let hung = yard.filter(|(id, prop)| {
        let ours = self::host(id) == Some(host) && prop.dressing().is_some_and(|p| p.hangs > 0.);
        ours && {
            let out = was.frame().unturn(prop.frame().turn(DVec2::Y));
            let wall = crate::geometry::wall_facing(was, out);
            was.holds(wall) && !now.holds(wall)
        }
    });
    hung.flat_map(|(id, prop)| {
        let name = &id[host.len() + 1..];
        let mut down = prop.plan.clone();
        down.broken.push(WALL.into());
        let left = down.standing_parts();
        let parts = prop.standing_parts().into_iter();
        parts
            .filter(move |p| !left.contains(p))
            .map(move |part| format!("{name}/{part}"))
    })
    .collect()
}

fn plan(prop: KitProp, at: DVec2, turn: f64, broken: Vec<String>) -> Site {
    let [w, _, d] = prop.kit().size.map(f64::from);
    let mut plan = Site::new(at.to_array(), [w, d], None);
    plan.prop = Some(crate::Prop::Kit(prop));
    plan.turn = turn;
    plan.broken = broken;
    plan
}

/// Build a prop, giving what fell of it as much ground on every side as is
/// `free`.
fn placed(
    id: String,
    prop: KitProp,
    mut plan: Site,
    floor: f32,
    free: impl Fn(Rect) -> bool,
) -> Placed {
    let Rect { frame, local } = plan.parcel(0.);
    // What falls of one that hangs lies as far off the wall as what stands.
    let back = if prop.kit().hangs > 0. { GAP } else { 0. };
    let mut room = [0, (back * -100.) as i8, 0, 0];
    let steps = if plan.broken.is_empty() {
        0
    } else {
        ROOM_STEPS
    };
    for side in (0..4).cycle().take(4 * steps) {
        let mut wider = room;
        wider[side] += ROOM_STEP;
        let [left, back, right, front] = wider.map(|cm| f64::from(cm) * 0.01);
        let local = Bounds {
            min: local.min - DVec2::new(left, back),
            max: local.max + DVec2::new(right, front),
        };
        if free(Rect { frame, local }) {
            room = wider;
        }
    }
    plan.prop = Some(crate::Prop::Kit(prop.with_room(room)));
    let site = PlacedSite::assemble(&id, plan, floor, None);
    (id, site)
}

/// Everything a prop must keep clear of besides its own building: the
/// ground that is painted, built or driven on.
#[derive(Clone, Default, PartialEq)]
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
    lamps: Vec<(glam::DVec3, &'static str)>,
}

impl<'a> Clearance<'a> {
    /// The same clearance of a layout, before any region adds its sites, to
    /// keep beyond it.
    pub(crate) fn kept(&self) -> Clearance<'static> {
        debug_assert!(self.sites.is_empty());
        let ribbons = self.ribbons.iter();
        Clearance {
            ribbons: (ribbons.map(|(line, r)| (Cow::Owned(line.to_vec()), *r))).collect(),
            reserved: self.reserved.clone(),
            sites: Vec::new(),
            junctions: self.junctions.clone(),
            lamps: self.lamps.clone(),
        }
    }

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

    /// Every junction of the streets as laid, less any within [`APART`] of
    /// one taken before it. This reads the streets alone, so every region
    /// of a package takes the same junctions, and closing a road or a gate
    /// moves nothing.
    pub(crate) fn junctions(&mut self, streets: &[DVec2]) {
        for &at in streets {
            if self.junctions.iter().all(|j| j.distance(at) >= APART) {
                self.junctions.push(at);
            }
        }
    }

    /// The lamps at the corners of each deck or flight whose kit has them.
    /// `legs` are the ways walked over the land, with their widest bodies.
    pub(crate) fn decks(&mut self, field: &crate::terrain::Field, legs: &[([DVec2; 2], f64)]) {
        for deck in field.decks.iter() {
            if let Some(name) = &deck.kit().lamp {
                let inset = f64::from(DRESSING.props[name].size[0]);
                self.lamps
                    .extend(deck.corners(inset, field, legs).map(|foot| (foot, &**name)));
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

    /// What of this can meet anything inside `area`.
    fn near(&self, area: Rect) -> Clearance<'_> {
        let ribbons = self.ribbons.iter().flat_map(|(line, radius)| {
            let keep = area.expanded(radius + MARGIN);
            let (dot, runs) = match &line[..] {
                [only] => (keep.contains(*only).then_some(&line[..]), None),
                _ => (
                    None,
                    Some(line.windows(2).filter(move |p| keep.cuts(p[0], p[1]))),
                ),
            };
            let met = dot.into_iter().chain(runs.into_iter().flatten());
            met.map(|part| (Cow::Borrowed(part), *radius))
        });
        let (reserved, sites) = (self.reserved.iter(), self.sites.iter());
        Clearance {
            ribbons: ribbons.collect(),
            reserved: reserved.filter(|a| a.overlaps(area)).copied().collect(),
            sites: sites.filter(|(_, b)| b.overlaps(area)).copied().collect(),
            ..Clearance::default()
        }
    }

    /// Whether a body that reaches `half` to every side stays on one street
    /// or path from `a` to `b`: nothing is ever set out there.
    pub(crate) fn carries(&self, [a, b]: [DVec2; 2], half: f64) -> bool {
        self.ribbons.iter().any(|(line, radius)| {
            line.windows(2).any(|p| {
                let along = p[1] - p[0];
                let off = |at: DVec2| {
                    let t = (at - p[0]).dot(along) / along.length_squared();
                    at.distance(p[0] + along * t.clamp(0., 1.))
                };
                off(a).max(off(b)) + half <= radius + MARGIN
            })
        })
    }

    /// Every place that sets out a prop of no building, the junctions and
    /// the feet of the crossings' lamps, with all the ground it may stand
    /// on. The region of the place holds the prop.
    pub(crate) fn public(&self) -> impl Iterator<Item = (DVec2, Bounds)> {
        let across = |name: &str| {
            let [w, _, d] = DRESSING.props[name].size.map(f64::from);
            w.hypot(d)
        };
        let commons = DRESSING.commons.iter().map(|name| across(name));
        let common = REACH + commons.fold(0., f64::max);
        // A common that would come nearer the edge of its region is left out.
        let junctions = self.junctions.iter().filter_map(move |&at| {
            let (reach, room) = (around(at, common), region(at).expanded(-SEAM));
            let ground = Bounds {
                min: reach.min.max(room.min),
                max: reach.max.min(room.max),
            };
            ground.min.cmple(ground.max).all().then_some((at, ground))
        });
        let lamps = (self.lamps.iter())
            .map(move |(foot, name)| (foot.xz(), around(foot.xz(), across(name))));
        junctions.chain(lamps)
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

fn around(at: DVec2, reach: f64) -> Bounds {
    Bounds {
        min: at - reach,
        max: at + reach,
    }
}

/// All the ground the yard of a building may take up, from its middle and
/// its door's entrance line.
pub(crate) fn yard_ground(center: DVec2, (door, outside): (DVec2, DVec2)) -> Bounds {
    let out = (outside - door).normalize() * SEAM;
    Rect::strip(center - out, center + out, SEAM).bounds()
}

/// The reach of a door leaf at every angle, so that a yard never depends
/// on how far a door stands open.
fn swing((door, start): (DVec2, DVec2)) -> Rect {
    let out = (start - door).normalize() * (SWING - 0.05);
    Rect::strip(door, door + out, 0.).expanded(SWING)
}

/// The parts a building raises outside its own walls, up to the height of
/// the tallest prop its yard may hold: a landing, canopy posts, a wheel, low
/// eaves, whatever stands out of its walls by more than `proud`. Each
/// keeps its heights above the floor, so that only props that reach them
/// avoid it.
/// Door leaves are left to [`swing`]. All lie in the plot's own frame.
fn low_parts(site: &PlacedSite, floor: f32, proud: f64) -> Vec<(Bounds, [f64; 2])> {
    let floor = f64::from(floor);
    let tall = groups(site)
        .iter()
        .flatten()
        .map(|name| DRESSING.props[name].top());
    let top = floor + tall.fold(0., f64::max);
    // A yard is laid out once, for the whole building: what breaks later
    // moves nothing beside it.
    let model = if site.broken.is_empty() {
        site.model.clone()
    } else {
        Model::build("", &site.mended(), floor as f32, 0.).into()
    };
    model
        .outside(site.parcel(proud), &[crate::Part::Door])
        .filter(|[lo, hi]| lo.y < top && hi.y > floor + LIFT)
        .map(|[lo, hi]| {
            let plan = Bounds {
                min: lo.xz(),
                max: hi.xz(),
            };
            (plan, [lo.y - floor, hi.y - floor])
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

/// The groups of props a building's shape sets out round it.
fn groups(site: &Site) -> &'static [Vec<String>] {
    let kit = crate::kit::kit().expect("building kit validated at placement");
    &kit.building(site.shape()).yard
}

/// Set out the yard of one building standing at `floor`.
pub(crate) fn yard(
    id: &str,
    site: &PlacedSite,
    floor: f32,
    clear: &Clearance,
    damage: &Damage,
    out: &mut Vec<Placed>,
) {
    let Some(door) = site.door else {
        return;
    };
    let groups = groups(site);
    if groups.is_empty() {
        return;
    }
    let clear = &clear.near(site.setback());
    let mut roll = Stream::new(seed(id, site), SLOT);
    // Set out in the upright plot and turned with it.
    let frame = site.frame();
    let band = site.setback().local;
    let own = site.padded(0.).local;
    let body = site.upright().body().parcel(0.).local;
    let parts = low_parts(site, floor, GAP);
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
    let mut set: Vec<(String, KitProp, Site)> = Vec::new();
    let mut named: BTreeMap<&str, u32> = BTreeMap::new();
    for group in groups {
        let items: Vec<_> = (group.iter())
            .map(|name| {
                let count = named.entry(name).or_default();
                *count += 1;
                let id = match count {
                    1 => format!("{id}/{name}"),
                    n => format!("{id}/{name}-{n}"),
                };
                (id, &DRESSING.props[name], KitProp::find(name))
            })
            .collect();
        let width = items
            .iter()
            .map(|(_, i, _)| f64::from(i.size[0]))
            .sum::<f64>()
            + SPACING * (items.len() - 1) as f64;
        // One that hangs shares its wall with the group that stands there.
        let hangs = items.iter().all(|(_, item, _)| item.hangs > 0.);
        let mut shared = sides.clone();
        let walls = if hangs { &mut shared } else { &mut sides };
        for side in walls {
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
                for (_, item, _) in &items {
                    let [w, _, d] = item.size.map(f64::from);
                    let hangs = item.hangs > 0.;
                    let gap = if hangs { FLUSH } else { GAP };
                    let centre = wall + along * (s + w * 0.5) + normal * (gap + d * 0.5);
                    let half = (along * w * 0.5 + normal * d * 0.5).abs();
                    let rect = Bounds {
                        min: centre - half,
                        max: centre + half,
                    };
                    let inside = rect.min.cmpge(band.min).all() && rect.max.cmple(band.max).all();
                    // A wing's wall is not the one its kit holds up there.
                    let fixed = !hangs || body.contains(centre - normal * (d * 0.5 + 2. * FLUSH));
                    if !inside
                        || !fixed
                        || rect.overlaps(own)
                        || (parts.iter()).any(|(p, [low, _])| *low < item.top() && p.overlaps(rect))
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
            // Each faces away from the wall.
            let quarters = [Side::South, Side::West, Side::North, Side::East];
            let quarter = quarters.iter().position(|s| *s == side).expect("a side");
            let turn = (site.turn + 90. * quarter as f64 + 180.).rem_euclid(360.) - 180.;
            let wall_up = site.holds(crate::geometry::wall_facing(site, normal));
            for ((id, item, prop), (centre, rect)) in items.into_iter().zip(rects) {
                // What hangs needs ground to fall on, as wide as it is deep.
                let [w, _, d] = item.size.map(f64::from);
                let wide = if hangs { (d - w).max(0.) * 0.5 } else { 0. };
                taken.push(Bounds {
                    min: rect.min - along.abs() * wide,
                    max: rect.max + along.abs() * wide,
                });
                let lies = Rect { frame, local: rect };
                if item.hangs == 0. && heaps.iter().any(|at| lies.contains(*at)) {
                    continue;
                }
                let mut broken = damage.get(&id).cloned().unwrap_or_default();
                if item.hangs > 0. && !wall_up {
                    broken.push(WALL.into());
                    broken.sort();
                }
                set.push((id, prop, plan(prop, frame.world(centre), turn, broken)));
            }
            break;
        }
    }
    // Only what is broken needs to know where its parts may lie.
    let mut kept = vec![site.padded(0.)];
    if set.iter().any(|(_, _, plan)| !plan.broken.is_empty()) {
        let low = low_parts(site, floor, 0.).into_iter();
        let low = low.filter(|(_, [low, _])| *low < FALLEN);
        kept.extend(low.map(|(local, _)| Rect { frame, local }));
    }
    // What hangs leaves its ground to what falls of its neighbours too.
    let standing: Vec<(String, Rect)> = (set.iter())
        .filter(|(_, prop, _)| prop.kit().hangs == 0.)
        .map(|(id, _, plan)| (id.clone(), plan.parcel(0.)))
        .collect();
    let band = site.setback();
    for (name, prop, plan) in set {
        let free = |ground: Rect| {
            ground.corners().iter().all(|c| band.contains(*c))
                && !kept.iter().any(|k| k.overlaps(ground))
                && !(standing.iter()).any(|(of, k)| *of != name && k.overlaps(ground))
                && clear.clears(id, ground)
        };
        out.push(placed(name.clone(), prop, plan, floor, free));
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

/// Everything set out in one streamed region: the yards of its buildings and
/// the commons whose junction it holds.
pub(crate) fn region_props<'s>(
    sites: impl Iterator<Item = (&'s String, &'s PlacedSite)> + Clone,
    grid: &crate::terrain::Lattice,
    clear: &Clearance<'s>,
    damage: &Damage,
) -> Vec<Placed> {
    let mut clear = clear.clone();
    for (id, site) in sites.clone() {
        clear.site(id, site);
    }
    let mut props = Vec::new();
    // Yard kits assume level ground. Do not float props around a raised plinth.
    // A tree at the edge of the land may be rooted past the end of the grid.
    let hosts = sites.filter(|(_, site)| site.door.is_some() && site.support.is_none());
    for (id, site) in hosts {
        let floor = grid.height(site.center) as f32;
        yard(id, site, floor, &clear, damage, &mut props);
    }
    let (origin, stride) = grid.extent();
    let middle = origin + (stride - 1) as f64 * 0.5;
    let holds = |at| region(at).contains(middle);
    let floor = |c| grid.height(c) as f32;
    commons(&clear, Some(grid), holds, floor, damage, &mut props);
    lamps(&clear, holds, damage, &mut props);
    props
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
    damage: &Damage,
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
            let id = format!("{COMMONS}/{name}_{}_{}", at.x.round(), at.y.round());
            let broken = damage.get(&id).cloned().unwrap_or_default();
            let prop = KitProp::find(name);
            let free = |ground| clear.clears("", ground);
            out.push(placed(id, prop, plan(prop, c, 0., broken), floor(c), free));
        }
    }
}

/// Stand the crossings' lamps whose feet the caller holds. A deck has no
/// free ground beside it, so what falls of one stays on the kerb under it.
pub(crate) fn lamps(
    clear: &Clearance,
    holds: impl Fn(DVec2) -> bool,
    damage: &Damage,
    out: &mut Vec<Placed>,
) {
    for (foot, name) in clear.lamps.iter().filter(|(foot, _)| holds(foot.xz())) {
        let id = format!("{COMMONS}/{name}_{:.1}_{:.1}", foot.x, foot.z);
        let broken = damage.get(&id).cloned().unwrap_or_default();
        let prop = KitProp::find(name);
        let plan = plan(prop, foot.xz(), 0., broken);
        out.push(placed(id, prop, plan, foot.y as f32, |_| false));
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
    if let Some(field) = &world.relief
        && !field.decks.is_empty()
    {
        clear.decks(field, &scene.walked_bodies());
    }
    for (id, site) in &world.sites {
        clear.site(id, site);
    }
    let inputs = crate::network::Inputs::laid(scene);
    if let Ok(network) = crate::network::Network::build(&inputs, |id| id) {
        clear.junctions(&network.junctions());
    }
    let damage = &world.props;
    let mut out = Vec::new();
    for (id, site) in &world.sites {
        if let Some(floor) = floor(world, site) {
            yard(id, site, floor, &clear, damage, &mut out);
        }
    }
    let grid = world.relief.as_ref().map(|f| &*f.grid);
    commons(
        &clear,
        grid,
        |_| true,
        |c| world.surface(c).0 as f32,
        damage,
        &mut out,
    );
    lamps(&clear, |_| true, damage, &mut out);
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
pub(crate) type YardKey = (Archetype, u32, Vec<(Bounds, [f64; 2])>, Vec<String>);

pub(crate) fn yard_key(world: &crate::World, id: &str, site: &PlacedSite) -> Option<YardKey> {
    site.door?;
    let floor = floor(world, site)?;
    let archetype = site.shape();
    let parts = low_parts(site, floor, GAP);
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
    fn footprint((_, p): &Placed) -> Bounds {
        p.padded(0.).bounds()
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
                (plan, [lo.y - base])
            })
            .collect();
        let props = resident(&world.snapshot());
        let mut sheltered = 0;
        for p in &props {
            let top = p.1.model.bounds[1].y - f64::from(floor);
            for (part, [low]) in &parts {
                if part.overlaps(footprint(p)) {
                    assert!(*low >= top, "{} reaches into a part {low} m up", p.0);
                    sheltered += 1;
                }
            }
        }
        assert!(sheltered > 0, "no prop stands under the wing's eaves");
    }

    #[test]
    fn a_stall_keeps_the_rain_off_until_a_post_goes() {
        let mut session = run(include_str!("../scenes/terrace.jsonl"));
        let props = resident(&session.world.snapshot());
        let (id, stall) = props.iter().find(|p| p.0 == "store/stall").unwrap();
        let [min, max] = stall.model.bounds;
        // Over the goods, under the canopy.
        let at = [
            stall.center.x,
            min.y + (max.y - min.y) * 0.6,
            stall.center.y,
        ];
        let cover = |s: &crate::Session| s.world.shelter(at, [0.; 2]).unwrap();
        assert_eq!(&cover(&session).unwrap().site, id);
        let post = format!(r#"{{"op":"break","id":"{id}","part":"post_a"}}"#);
        session
            .execute(serde_json::from_str(&post).unwrap())
            .unwrap();
        assert!(cover(&session).is_none_or(|hit| hit.site != *id));
    }

    #[test]
    fn street_junctions_hold_wells_on_dry_open_ground() {
        let session = run(include_str!("../scenes/readiness.jsonl"));
        let world = &session.world;
        let props = clear_yards(world);
        let wells: Vec<_> = props.iter().filter(|p| p.0.starts_with(COMMONS)).collect();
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
