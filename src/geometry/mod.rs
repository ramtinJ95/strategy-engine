//! One site assembly for rendering, picking and physical queries. Keep boxes
//! solid until the renderer needs triangles; in particular, the hinge must
//! transform the entire leaf, including the knob and braces, just once.
#[cfg(test)]
mod assembly;
mod curtain;
pub(crate) use crate::basis::finish;
pub(crate) use crate::kit::parts::Placement;
mod foundation;
mod gatehouse;
mod house;
mod landmark;
pub(crate) mod nature;
mod probe;
mod rubble;
mod store;
mod watermill;
use crate::{
    Finish, Landmark, Part, Site,
    barrier::seat::Seat,
    kit::parts::PartId,
    spatial::{Frame, Rect},
};
pub(crate) use finish::Veil;
pub(crate) use foundation::Foundation;
#[cfg(test)]
pub(crate) use gatehouse::drawn::check_drawn;
use glam::{DVec2, DVec3, Vec3, Vec3Swizzles};
pub(crate) use house::wall_facing;
pub(crate) use house::{FLOOR, RoomWall};
#[cfg(test)]
pub(crate) use house::{bays, building_parts};
pub(crate) use probe::{Cast, Standing, contact_order};
pub use probe::{Doorway, Hit};
pub(crate) use rubble::Bulk;
#[cfg(test)]
use rubble::drawn_parts;
use std::ops::Range;

// sRGB pigments; fourth byte selects the surface pattern in settlement.wgsl.
pub(crate) use crate::basis::Paint;
const STONE: Paint = [154, 147, 132, finish::STONE];
pub(crate) const TIMBER: Paint = [91, 56, 42, finish::TIMBER];
const OAK: Paint = [151, 87, 47, finish::TIMBER];
const IRON: Paint = [54, 46, 45, finish::PLAIN];
const ASHLAR: Paint = [155, 140, 123, finish::STONE];
pub(crate) const LANTERN_CAP: Paint = [236, 171, 48, finish::PLAIN];
pub(crate) const GLASS: Paint = [75, 105, 117, finish::GLOW];
pub(crate) const PANE_DEPTH: f32 = 0.04;

// A kit choice pairs a pigment with a named atlas surface. In
// particular, glass, canvas and metal use the untextured plain layer.
fn painted(surface: &str, [r, g, b]: [u8; 3]) -> Paint {
    [
        r,
        g,
        b,
        crate::finish_code(surface).expect("built-in building finish"),
    ]
}

impl Finish {
    pub(crate) fn paint(self) -> Paint {
        match self {
            Self::Lime => painted("plaster", [238, 210, 164]),
            Self::Ochre => painted("plaster", [230, 187, 131]),
            Self::Sage => painted("plaster", [205, 218, 198]),
            Self::Chalk => painted("plaster", [243, 219, 194]),
            Self::Tile => painted("tile", [138, 82, 56]),
            Self::Slate => painted("tile", [77, 99, 125]),
            Self::Clay => painted("tile", [173, 73, 42]),
            Self::Stone => painted("stone", [154, 147, 132]),
            Self::Timber => painted("timber", [91, 56, 42]),
            Self::Oak => painted("oak", [169, 99, 51]),
            Self::Brass => painted("plain", [224, 169, 66]),
            Self::Plank => painted("floorboards", [187, 131, 79]),
            Self::Glass => GLASS,
            Self::Ember => [104, 58, 40, finish::GLOW],
        }
    }
}

// A lantern that belongs to the building's shape is tiled as its roof is.
// One added in the editor has a separately painted cap.
fn lantern_tile(kit: &crate::kit::BuildingKit, site: &Site, tile: Paint) -> Paint {
    let own = |c: crate::Construction| kit.building(c.archetype).landmark;
    if site.construction.and_then(own) == Some(Landmark::Lantern) {
        tile
    } else {
        painted("tile", [81, 148, 127])
    }
}

fn pigments(id: &str, site: &Site) -> (Paint, Paint) {
    if let Some(c) = site.construction {
        return (c.plaster.paint(), c.tile.paint());
    }
    // Older plans identify a palette by seed, or by site ID for unseeded roofs.
    let roofs = [Finish::Tile, Finish::Slate, Finish::Clay];
    let walls = [Finish::Lime, Finish::Ochre, Finish::Sage, Finish::Chalk];
    let seed = site.asset_seed.map(|s| s as usize);
    let tile = match site.landmark {
        Some(Landmark::Sails) => Finish::Slate.paint(),
        Some(Landmark::TwinStacks) => Finish::Clay.paint(),
        Some(Landmark::Lantern) => painted("tile", [51, 105, 94]),
        None => {
            let key = seed.unwrap_or_else(|| id.bytes().map(usize::from).sum());
            roofs[key % roofs.len()].paint()
        }
    };
    (walls[seed.unwrap_or_default() % walls.len()].paint(), tile)
}

/// The paint of a part surface: a kit role, a fixed finish, or one of the
/// placement's two slots.
pub(crate) fn surface_paint(
    kit: &crate::kit::BuildingKit,
    surface: crate::kit::parts::Surface,
    slots: [Paint; 2],
) -> Paint {
    use crate::kit::parts::{Slot, Surface};
    match surface {
        Surface::Slot(Slot::Frame) => kit.frame.paint(),
        Surface::Slot(Slot::Foundation) => kit.foundation.paint(),
        Surface::Slot(Slot::Placed) => slots[0],
        Surface::Slot(Slot::Wall) => slots[1],
        Surface::Finish(finish) => finish.paint(),
    }
}

pub(crate) fn ground(p: DVec2, elevation: f32) -> Vec3 {
    Vec3::new(p.x as f32, elevation, p.y as f32)
}

fn turned(frame: Frame, v: Vec3) -> Vec3 {
    ground(frame.turn(v.as_dvec3().xz()), v.y)
}

pub(crate) use crate::basis::{BODY_CLEARANCE, MAX_BODY_HEIGHT};

/// Clearance relative to the local terrain. Allow 4 cm above the raised
/// floor for the rug. Both the probe and the moving body use this height.
pub(crate) fn body(width: f64, height: f64) -> Result<(DVec3, f64), String> {
    if !(0.1..=2.).contains(&width) || !(0.5..=MAX_BODY_HEIGHT).contains(&height) {
        return Err("body width must be 0.1..2 m and height 0.5..3 m".into());
    }
    Ok((
        DVec3::new(width, height, width),
        BODY_CLEARANCE + height * 0.5,
    ))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Shape {
    Block { center: Vec3, axes: [Vec3; 3] },
    Triangle([Vec3; 3]),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Section {
    pub part: Part,
    pub range: Range<usize>,
}

/// Pieces of one section that draw one part of its kit, the unit a break
/// takes out. Pieces under no name belong to the ground floor and stay.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Span {
    pub name: &'static str,
    pub range: Range<usize>,
}

/// A rigid set of pieces that turns about a horizontal axle, driven by
/// the water its lowest point stands in.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Rotor {
    pub hub: Vec3,
    /// Unit and horizontal. Positive rates turn right-handed about it.
    pub axle: Vec3,
    pub radius: f32,
    /// Immersion in metres at which the buckets take the full current.
    pub dip: f32,
    /// Rim speed as a fraction of the current across the wheel.
    pub rim_ratio: f32,
    /// Pieces that carry the rotor without turning; seated with it.
    pub frame: Range<usize>,
    /// Hub height as built, before any seat on a race.
    pub rest: f32,
    pub pieces: Range<usize>,
    /// The channel that brings water under the rotor, if it has one.
    pub race: Option<crate::kit::Race>,
}

impl Rotor {
    /// Plan position of the rotor's lowest point, where it meets water.
    pub(crate) fn bottom(&self) -> glam::DVec2 {
        glam::DVec2::new(self.hub.x.into(), self.hub.z.into())
    }

    /// Turning rate in rad/s from the water at the rotor's lowest point:
    /// the rim runs at a fixed fraction of the current across the wheel,
    /// in proportion to the paddles' immersion up to full dip. Positive
    /// turns right-handed about the axle. A query with no data at the
    /// paddles (outside a region's lattice) is no water.
    pub(crate) fn rate(&self, water: impl Fn(glam::DVec2) -> Option<crate::Water>) -> f32 {
        let bottom = self.hub - glam::Vec3::Y * self.radius;
        let Some(water) = water(self.bottom()) else {
            return 0.;
        };
        let Some(surface) = water.surface_elevation else {
            return 0.;
        };
        let immersion = (surface as f32 - bottom.y).clamp(0., self.dip) / self.dip;
        // At the bottom the rim moves along UP x axle for a positive rate.
        let across = glam::Vec3::Y.cross(self.axle);
        let current = water
            .current
            .as_vec2()
            .dot(glam::Vec2::new(across.x, across.z));
        self.rim_ratio * current * immersion / self.radius
    }
}

pub(crate) fn in_units(units: [Vec3; 3], v: Vec3) -> Vec3 {
    units[0] * v.x + units[1] * v.y + units[2] * v.z
}

/// A placement's centre, unit axes and half size.
pub(crate) type PartFrame = (Vec3, [Vec3; 3], Vec3);

/// A spot of a part in the world, and what sets it apart from the like of it
/// on other parts, in 0..1.
pub(crate) fn socket(
    (center, units, half): PartFrame,
    c: crate::kit::parts::Corner,
) -> (Vec3, f32) {
    let at = center + in_units(units, c.anchor * half + c.offset);
    // Any even spread over the lamps of a street will do.
    (
        at,
        (at.x * 0.377 + at.z * 0.619 + at.y * 0.23).rem_euclid(1.),
    )
}

impl Rotor {
    /// Ray parameter where a cast from `start` along `step` first meets
    /// the volume this rotor sweeps as it turns: the union of what each
    /// piece sweeps, a cylinder about the axle spanning that piece's own
    /// reach and length. Picking reads this volume, so a click lands on
    /// the rotor at whatever angle it is shown and nowhere else.
    pub(crate) fn swept(
        &self,
        pieces: &[(Shape, Paint)],
        start: DVec3,
        step: DVec3,
    ) -> Option<f64> {
        let (hub, axle) = (self.hub.as_dvec3(), self.axle.as_dvec3());
        let (o, d) = (start - hub, step);
        let (oa, da) = (o.dot(axle), d.dot(axle));
        let (op, dp) = (o - axle * oa, d - axle * da);
        let mut nearest: Option<f64> = None;
        for (shape, _) in pieces {
            let Shape::Block { center, axes } = shape else {
                continue;
            };
            let (mut radius, mut lo, mut hi) = (0f64, f64::INFINITY, f64::NEG_INFINITY);
            for corner in 0..8 {
                let p = (0..3).fold(center.as_dvec3() - hub, |p, k| {
                    let sign = if corner & (1 << k) == 0 { -1. } else { 1. };
                    p + axes[k].as_dvec3() * sign
                });
                let along = p.dot(axle);
                radius = radius.max((p - axle * along).length());
                (lo, hi) = (lo.min(along), hi.max(along));
            }
            let mut hits = Vec::with_capacity(4);
            let a = dp.length_squared();
            let b = 2. * op.dot(dp);
            let disc = b * b - 4. * a * (op.length_squared() - radius * radius);
            if a > 0. && disc >= 0. {
                hits.extend(
                    [-1., 1.]
                        .map(|s| (-b + s * disc.sqrt()) / (2. * a))
                        .into_iter()
                        .filter(|t| (lo..=hi).contains(&(oa + t * da))),
                );
            }
            if da != 0. {
                hits.extend(
                    [lo, hi]
                        .map(|s| (s - oa) / da)
                        .into_iter()
                        .filter(|t| (op + dp * *t).length() <= radius),
                );
            }
            for t in hits.into_iter().filter(|t| *t >= 0.) {
                nearest = Some(nearest.map_or(t, |n| n.min(t)));
            }
        }
        nearest
    }
}

#[derive(Clone, Default, Debug, PartialEq)]
pub(crate) struct Model {
    pub pieces: Vec<(Shape, Paint)>,
    pub sections: Vec<Section>,
    /// In order, each within one section and none within another.
    pub spans: Vec<Span>,
    pub bounds: [DVec3; 2],
    pub tree: Option<TreeBounds>,
    pub form: Option<Box<nature::Tree>>,
    pub rotors: Vec<Rotor>,
    /// Ordered by piece range; each lies within one section.
    pub placements: Vec<Placement>,
    #[cfg(test)]
    shell_end: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TreeBounds {
    pub trunk: [DVec3; 2],
    pub crown: [DVec3; 2],
}

impl Model {
    pub(crate) fn retained_bytes(&self) -> usize {
        size_of::<Self>() + 2 * size_of::<usize>() // Arc counters
            + self.pieces.capacity() * size_of::<(Shape,Paint)>()
            + self.sections.capacity() * size_of::<Section>()
            + self.spans.capacity() * size_of::<Span>()
            + self.rotors.capacity() * size_of::<Rotor>()
            + self.placements.capacity() * size_of::<Placement>()
            + self.form.as_deref().map_or(0, size_of_val)
    }

    pub fn build(id: &str, site: &Site, elevation: f32, crown_rise: f32) -> Self {
        Self::on_land(id, site, elevation, crown_rise, &|_| elevation)
    }

    /// A site whose rubble lies on the `land` around it, given as the height
    /// of any place there.
    pub(crate) fn on_land(
        id: &str,
        site: &Site,
        elevation: f32,
        crown_rise: f32,
        land: &dyn Fn(DVec2) -> f32,
    ) -> Self {
        // Every kit is assembled upright; the finished building turns.
        if site.turn != 0. {
            let turned = |p| land(site.frame().world(p));
            let upright = site.upright();
            let mut model = Self::on_land(id, &upright, elevation, crown_rise, &turned);
            model.turn(site.frame());
            return model;
        }
        let mut model = Self::default();
        if site.door.is_some() {
            let (plaster, tile) = pigments(id, site);
            let kit = crate::kit::kit().expect("building kit validated at placement");
            model.house(site, plaster, tile, kit);
            if !site.broken.is_empty() {
                model.ruin(site, kit, |p| land(site.center + p) - elevation);
            }
        } else if let Some(barrier) = &site.barrier {
            return Self::barrier(site, barrier, &Seat::level(elevation));
        } else if let Some(crate::Prop::Kit(prop)) = site.prop {
            model.prop(site, prop, |p| land(site.center + p) - elevation);
        } else if let Some(prop) = site.prop {
            model.nature(site, prop, crown_rise, elevation);
        } else {
            model.section(Part::Basin, |m| m.basin(site));
        }
        if elevation != 0. {
            model.translate(Vec3::Y * elevation);
        }
        model.bounds = if let Some(form) = &model.form {
            let trunk = Self::extent(std::iter::once(form.trunk()));
            let crown = Self::extent(form.limbs().chain(form.foliage().map(|(s, _)| s)));
            if site.high_crown {
                debug_assert!(crown[0].y - f64::from(elevation + crown_rise) > BODY_CLEARANCE + 3.);
                model.tree = Some(TreeBounds { trunk, crown });
            }
            [trunk[0].min(crown[0]), trunk[1].max(crown[1])]
        } else {
            Self::extent(model.pieces.iter().map(|&(s, _)| s))
        };
        model
    }

    /// Turn the finished assembly, with every rotor and placement.
    fn turn(&mut self, frame: Frame) {
        let at = |p: Vec3| ground(frame.world(p.as_dvec3().xz()), p.y);
        let along = |v: Vec3| turned(frame, v);
        for (piece, _) in &mut self.pieces {
            match piece {
                Shape::Block { center, axes } => {
                    *center = at(*center);
                    *axes = axes.map(along);
                }
                Shape::Triangle(points) => *points = points.map(at),
            }
        }
        for rotor in &mut self.rotors {
            rotor.hub = at(rotor.hub);
            rotor.axle = along(rotor.axle);
        }
        for placement in &mut self.placements {
            placement.center = at(placement.center);
            placement.units = placement.units.map(along);
        }
        self.bounds = Self::extent(self.pieces.iter().map(|&(s, _)| s));
    }

    /// A barrier piece on the ground of its seat, without what is broken of
    /// it and all that rested on that, which lies there as rubble.
    pub(crate) fn barrier(site: &Site, barrier: &crate::Barrier, seat: &Seat) -> Self {
        let kit = barrier.kit.kit();
        let mut model = Self::whole(site, kit, barrier, seat);
        if !site.broken.is_empty() {
            model.wreck(site, &rubble::Lot::line(site, kit, barrier.piece, seat));
        }
        model.translate(ground(site.center, seat.level));
        model.bounds = Self::extent(model.pieces.iter().map(|&(s, _)| s));
        model
    }

    /// A prop of a yard on the ground at the middle of its plot, without
    /// what is broken of it, which lies there.
    fn prop(
        &mut self,
        site: &Site,
        set: crate::kit::dressing::KitProp,
        land: impl Fn(DVec2) -> f32,
    ) {
        let prop = set.kit();
        let kit = crate::kit::kit().expect("building kit validated at placement");
        self.section(Part::Prop, |m| {
            for f in &prop.fittings {
                let center = f.center + Vec3::Y * prop.hangs;
                let frame = (center, [Vec3::X, Vec3::Y, Vec3::Z], f.half);
                m.place(kit, f.part, frame, [f.placed, [0; 4]]);
            }
        });
        // Each shape of a recipe is one piece.
        self.spans = (prop.runs.iter())
            .map(|(name, range)| Span {
                name,
                range: range.clone(),
            })
            .collect();
        if !site.broken.is_empty() {
            // What carries a light is drawn by the piece from here on, but
            // its lights still burn.
            let lights = |p: &Placement| !crate::kit::parts::parts().lights(p.part).is_empty();
            let whole = std::mem::take(&mut self.placements);
            let (lit, others): (Vec<_>, _) = whole.into_iter().partition(lights);
            self.placements = others;
            self.wreck(site, &rubble::Lot::prop(site, set, land));
            self.placements.splice(
                0..0,
                lit.into_iter().map(|p| Placement { pieces: 0..0, ..p }),
            );
        }
        self.translate(ground(site.center, 0.));
    }

    // The piece as built, about the middle of its plot.
    fn whole(
        site: &Site,
        kit: &'static crate::barrier::Kit,
        barrier: &crate::Barrier,
        seat: &Seat,
    ) -> Self {
        use crate::barrier::{Piece, Top, TowerForm};
        let mut model = Self::default();
        match barrier.piece {
            Piece::Opening => model.gatehouse(site, kit, barrier.closed, seat),
            Piece::Panel => model.courses(site, kit, seat),
            Piece::Tower => {
                let roofed = barrier.top() == Top::Roofed;
                match &kit.tower.form {
                    TowerForm::Masonry => model.lookout(kit, roofed, seat),
                    TowerForm::Frame(frame) => {
                        model.frame_tower(kit, kit.tower.size as f32, frame, roofed, seat);
                    }
                }
            }
        }
        model
    }

    fn translate(&mut self, offset: Vec3) {
        self.shift(0, offset);
    }

    // Move the pieces from `start` on, with any rotor or placement built
    // from them.
    fn shift(&mut self, start: usize, offset: Vec3) {
        self.offset(start..self.pieces.len(), offset);
    }

    /// Set rotor `index` with its frame so that its hub stands at height
    /// `hub`, or at the height it was built at for None. Returns whether
    /// anything moved.
    pub(crate) fn seat(&mut self, index: usize, hub: Option<f32>) -> bool {
        let rotor = &self.rotors[index];
        let (rest, rise) = (rotor.rest, hub.unwrap_or(rotor.rest) - rotor.hub.y);
        if rise == 0. {
            return false;
        }
        self.offset(rotor.frame.start..rotor.pieces.end, Vec3::Y * rise);
        self.rotors[index].rest = rest;
        if self.tree.is_none() {
            self.bounds = Self::extent(self.pieces.iter().map(|&(s, _)| s));
        }
        true
    }

    // Move a run of pieces, with any rotor or placement built from them.
    fn offset(&mut self, range: Range<usize>, offset: Vec3) {
        for rotor in &mut self.rotors {
            if range.contains(&rotor.pieces.start) {
                rotor.hub += offset;
                rotor.rest += offset.y;
            }
        }
        for placement in &mut self.placements {
            if range.contains(&placement.pieces.start) {
                placement.center += offset;
            }
        }
        for (piece, _) in &mut self.pieces[range] {
            match piece {
                Shape::Block { center, .. } => *center += offset,
                Shape::Triangle(points) => {
                    for p in points {
                        *p += offset;
                    }
                }
            }
        }
    }

    // Probes and the CPU picker always traverse the full shared shape.
    pub fn parts(&self) -> impl Iterator<Item = (Part, impl Iterator<Item = (Shape, Paint)>)> {
        let sections = self
            .sections
            .iter()
            .map(|s| (s.part, &self.pieces[s.range.clone()]));
        let tree_parts = [Part::Trunk, Part::Foliage]
            .into_iter()
            .take(if self.form.is_some() { 2 } else { 0 })
            .map(|p| (p, &[][..]));
        sections.chain(tree_parts).map(|(part, pieces)| {
            let wood = self
                .form
                .iter()
                .filter(move |_| part == Part::Trunk)
                .flat_map(|t| {
                    std::iter::once(t.trunk())
                        .chain(t.limbs())
                        .map(|s| (s, TIMBER))
                });
            let leaves = self
                .form
                .iter()
                .filter(move |_| part == Part::Foliage)
                .flat_map(|t| t.foliage());
            (part, pieces.iter().copied().chain(wood).chain(leaves))
        })
    }

    /// The same shapes as [`Model::parts`], grouped by what they do to sight.
    /// Those it thins in come as closed bodies: a block alone, a layer of a
    /// crown together.
    pub(crate) fn bodies(&self) -> impl Iterator<Item = (Part, Veil, Vec<Shape>)> {
        let crowns = self.form.iter().flat_map(|t| t.crown_layers());
        let crowns = crowns.map(|(shapes, code)| (Part::Foliage, finish::veil(code), shapes));
        let rest = self.parts().filter(|(part, _)| {
            // Drawn from the tree's own form above.
            self.form.is_none() || *part != Part::Foliage
        });
        let rest = rest.flat_map(|(part, pieces)| {
            let mut bodies: Vec<(Part, Veil, Vec<Shape>)> = Vec::new();
            for (shape, paint) in pieces {
                let veil = finish::veil(paint[3]);
                match bodies.last_mut() {
                    Some((_, of, body)) if *of == veil && veil == Veil::Solid => body.push(shape),
                    _ => bodies.push((part, veil, vec![shape])),
                }
            }
            bodies
        });
        rest.chain(crowns)
    }

    /// The extent of every piece that reaches out of the plan `skin`, in
    /// its frame, leaving out the sections in `skip`.
    pub(crate) fn outside(
        &self,
        Rect { frame, local: skin }: Rect,
        skip: &[Part],
    ) -> impl Iterator<Item = [DVec3; 2]> {
        let skipped: Vec<_> = (self.sections.iter())
            .filter(|s| skip.contains(&s.part))
            .map(|s| s.range.clone())
            .collect();
        (self.pieces.iter().enumerate())
            .filter(move |(i, _)| !skipped.iter().any(|r| r.contains(i)))
            .map(move |(_, &(shape, _))| Self::extent_in(frame, std::iter::once(shape)))
            .filter(move |[lo, hi]| {
                !(lo.xz().cmpge(skin.min).all() && hi.xz().cmple(skin.max).all())
            })
    }

    // Include roof overhangs, open leaves and attachments outside
    // the parcel. Use the same double precision as the sweep.
    pub(crate) fn extent(pieces: impl Iterator<Item = Shape>) -> [DVec3; 2] {
        Self::extent_in(Frame::UPRIGHT, pieces)
    }

    fn extent_in(frame: Frame, pieces: impl Iterator<Item = Shape>) -> [DVec3; 2] {
        let flat = |p: DVec2, y| DVec3::new(p.x, y, p.y);
        let at = |p: DVec3| flat(frame.local(p.xz()), p.y);
        let along = |v: DVec3| flat(frame.unturn(v.xz()), v.y);
        let mut lo = DVec3::splat(f64::INFINITY);
        let mut hi = -lo;
        for piece in pieces {
            match piece {
                Shape::Block { center, axes } => {
                    let extent: DVec3 = axes.iter().map(|axis| along(axis.as_dvec3()).abs()).sum();
                    let center = at(center.as_dvec3());
                    lo = lo.min(center - extent);
                    hi = hi.max(center + extent);
                }
                Shape::Triangle(points) => {
                    for p in points.map(|p| at(p.as_dvec3())) {
                        lo = lo.min(p);
                        hi = hi.max(p);
                    }
                }
            }
        }
        [lo, hi]
    }

    fn section(&mut self, part: Part, emit: impl FnOnce(&mut Self)) {
        let start = self.pieces.len();
        emit(self);
        self.sections.push(Section {
            part,
            range: start..self.pieces.len(),
        });
    }

    /// A section that draws the kit part `name`.
    fn named(&mut self, part: Part, name: &'static str, emit: impl FnOnce(&mut Self)) {
        self.section(part, |m| m.span(name, emit));
    }

    /// Pieces of a section that draw the kit part `name`.
    fn span(&mut self, name: &'static str, emit: impl FnOnce(&mut Self)) {
        let start = self.pieces.len();
        emit(self);
        self.mark(name, start);
    }

    /// Name the pieces emitted since `start`.
    fn mark(&mut self, name: &'static str, start: usize) {
        if self.pieces.len() > start {
            self.spans.push(Span {
                name,
                range: start..self.pieces.len(),
            });
        }
    }

    /// Expand one shared part into pieces and record the placement.
    /// Place what the kit names for a spot, if it names anything.
    fn carry(
        &mut self,
        kit: &crate::kit::BuildingKit,
        carried: Option<&crate::kit::Carried>,
        frame: (Vec3, [Vec3; 3], Vec3),
    ) -> bool {
        if let Some(c) = carried {
            let part = crate::kit::parts::parts().id(&c.part);
            self.place(
                kit,
                part,
                frame,
                c.paints.each_ref().map(|p| {
                    (p.paint(crate::finish_code)).expect("finish checked when the kit loads")
                }),
            );
        }
        carried.is_some()
    }

    pub(crate) fn place(
        &mut self,
        kit: &crate::kit::BuildingKit,
        part: PartId,
        (center, units, half): (Vec3, [Vec3; 3], Vec3),
        slots: [Paint; 2],
    ) {
        use crate::kit::parts::Prim;
        let paint = |surface| surface_paint(kit, surface, slots);
        let local = |c: crate::kit::parts::Corner| c.anchor * half + c.offset;
        let world = |p: Vec3| center + units[0] * p.x + units[1] * p.y + units[2] * p.z;
        let start = self.pieces.len();
        for prim in crate::kit::parts::parts().prims(part) {
            match *prim {
                Prim::Box([lo, hi], surface) => {
                    let [lo, hi] = [local(lo), local(hi)];
                    let mid = (lo + hi) * 0.5;
                    let extent = (hi - lo) * 0.5;
                    self.oriented_block(
                        world(mid),
                        units[0] * extent.x,
                        units[1] * extent.y,
                        units[2] * extent.z,
                        paint(surface),
                    );
                }
                Prim::Triangle(corners, surface) => {
                    self.triangle(corners.map(|c| world(local(c))), paint(surface));
                }
            }
        }
        self.placements.push(Placement {
            part,
            center,
            units,
            half,
            slots,
            pieces: start..self.pieces.len(),
        });
    }

    fn triangle(&mut self, points: [Vec3; 3], paint: Paint) {
        self.pieces.push((Shape::Triangle(points), paint));
    }

    fn quad(&mut self, [a, b, c, d]: [Vec3; 4], paint: Paint) {
        self.triangle([a, b, c], paint);
        self.triangle([a, c, d], paint);
    }

    fn block(&mut self, center: Vec3, size: Vec3, paint: Paint) {
        let d = size * 0.5;
        let x = Vec3::X * d.x;
        let y = Vec3::Y * d.y;
        let z = Vec3::Z * d.z;
        self.oriented_block(center, x, y, z, paint);
    }

    fn oriented_block(&mut self, center: Vec3, x: Vec3, y: Vec3, z: Vec3, paint: Paint) {
        self.pieces.push((
            Shape::Block {
                center,
                axes: [x, y, z],
            },
            paint,
        ));
    }

    // All braces lie in a vertical plane; the normal is a parcel axis.
    fn brace(&mut self, a: Vec3, b: Vec3, n: Vec3, thickness: f32, paint: Paint) {
        let half = (b - a) * 0.5;
        let edge = n * (thickness * 0.5);
        self.oriented_block(a + half, half, edge, half.normalize().cross(edge), paint);
    }

    fn basin(&mut self, site: &Site) {
        let c = ground(site.center, 0.);
        let w = site.size.x as f32;
        let d = site.size.y as f32;
        // A stone floor, rim walls to the coping, and the water filling the
        // bowl between them: its bottom sinks just into the floor and its
        // sides stand a centimetre off the walls, so only its surface shows.
        const FLOOR: f32 = 0.3;
        const SURFACE: f32 = 0.73;
        const TOP: f32 = 0.82;
        self.block(c + Vec3::Y * FLOOR * 0.5, Vec3::new(w, FLOOR, d), STONE);
        self.block(
            c + Vec3::Y * (FLOOR - 0.01 + SURFACE) * 0.5,
            Vec3::new(w - 0.38, SURFACE - FLOOR + 0.01, d - 0.38),
            finish::water(glam::Vec2::ZERO, 0.),
        );
        let wall = c + Vec3::Y * (FLOOR + TOP) * 0.5;
        for sign in [-1., 1.] {
            self.block(
                wall + Vec3::X * sign * (w - 0.18) * 0.5,
                Vec3::new(0.18, TOP - FLOOR, d),
                STONE,
            );
            self.block(
                wall + Vec3::Z * sign * (d - 0.18) * 0.5,
                Vec3::new(w - 0.36, TOP - FLOOR, 0.18),
                STONE,
            );
        }
        // The column stands on the floor, through the water.
        let column = Vec3::new(0.48, 1.5 - FLOOR, 0.48);
        self.block(c + Vec3::Y * (FLOOR + 1.5) * 0.5, column, STONE);
        self.block(c + Vec3::Y * 1.5, Vec3::new(0.82, 0.18, 0.82), STONE);
    }
}
