//! How a site stands in the way of roads: its frame, setback, parcel and door.
use super::{DOOR_LANDING, PATH_RADIUS, ROAD_RADIUS, SETBACK};
use crate::spatial::{Bounds, Frame, Rect};
use crate::{Side, Site};
use glam::{DVec2, Vec3Swizzles};
impl Site {
    /// How the plot stands on the ground. Every footprint, door and yard is
    /// worked out for the upright plot and turned through this.
    pub(crate) fn frame(&self) -> Frame {
        if self.turn == 0. {
            return Frame::UPRIGHT;
        }
        // A quarter turn is exact, so its walls stay on the grid.
        let quarters = self.turn / 90.;
        let along = if quarters.fract() == 0. {
            (0..quarters.rem_euclid(4.) as u8).fold(DVec2::X, |v, _| v.perp())
        } else {
            DVec2::from_angle(self.turn.to_radians())
        };
        Frame::new(self.center, along)
    }

    /// The same plot before its turn.
    pub(crate) fn upright(&self) -> std::borrow::Cow<'_, Site> {
        if self.turn == 0. {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut plan = self.clone();
        plan.turn = 0.;
        std::borrow::Cow::Owned(plan)
    }

    /// Center and size of the building's body in the upright plot, without cloning `Site`.
    pub(crate) fn upright_body_rect(&self) -> (DVec2, DVec2) {
        let mut center = self.center;
        let mut size = self.size;
        if let Some(door) = self.door
            && let Some(c) = self.construction
        {
            for wing in c.wings.iter() {
                let strip = f64::from(wing.depth());
                let out = wing.side().normal(door);
                center -= out * (strip * 0.5);
                size -= out.abs() * strip;
            }
        }
        (center, size)
    }

    fn turned(&self, local: Bounds) -> Rect {
        Rect {
            frame: self.frame(),
            local,
        }
    }

    pub(crate) fn padded(&self, margin: f64) -> Rect {
        self.turned(self.upright_padded(margin))
    }

    fn upright_padded(&self, margin: f64) -> Bounds {
        if self.high_crown {
            return self.trunk().expanded(margin);
        }
        let mut b = self.upright_parcel(margin);
        // Measure clearance for paths, roads and neighbouring sites from
        // the projecting structure rather than the wall behind it.
        let projection = if self.loading_bay() {
            Some((self.upright_jamb().0, Self::LOADING_REACH))
        } else {
            self.upright_rotor()
                .map(|(rotor, end)| (end, rotor.reach()))
        };
        if let Some((end, distance)) = projection {
            let reach = end.xz().as_dvec2() * distance;
            b.min += reach.min(DVec2::ZERO);
            b.max += reach.max(DVec2::ZERO);
        }
        b
    }

    pub(crate) fn setback(&self) -> Rect {
        self.padded(SETBACK)
    }

    pub(crate) fn blocks(&self, road: &[DVec2]) -> bool {
        self.obstructs(road, ROAD_RADIUS)
    }

    // A damaged piece stands in the way only where something of it does.
    pub(crate) fn obstructs(&self, road: &[DVec2], clearance: f64) -> bool {
        let blocks = |b: Rect| road.windows(2).any(|p| b.cuts(p[0], p[1]));
        match self.wreckage() {
            Some(left) => left
                .into_iter()
                .any(|b| blocks(b.expanded(clearance).into())),
            None => blocks(self.padded(clearance)),
        }
    }
}

impl Site {
    pub(crate) fn parcel(&self, margin: f64) -> Rect {
        self.turned(self.upright_parcel(margin))
    }

    fn upright_parcel(&self, margin: f64) -> Bounds {
        let half = self.size * 0.5 + DVec2::splat(margin);
        Bounds {
            min: self.center - half,
            max: self.center + half,
        }
    }

    // The sill stays on the wall; only turn once clear of the posts.
    pub(crate) fn entrance(&self) -> Option<(DVec2, DVec2)> {
        Some((
            self.door_on(self.parcel(0.))?,
            self.door_on(self.padded(SETBACK))?,
        ))
    }

    pub(crate) fn door_apron(&self) -> Option<Rect> {
        Some(apron(self.entrance()?))
    }

    // The door stands in the middle of the body's front wall, which a
    // side wing moves along the parcel's front.
    pub(super) fn door_on(&self, Rect { frame, local: b }: Rect) -> Option<DVec2> {
        let mid = self.upright_body_rect().0;
        Some(frame.world(match self.door? {
            Side::North => DVec2::new(mid.x, b.min.y),
            Side::East => DVec2::new(b.max.x, mid.y),
            Side::South => DVec2::new(mid.x, b.max.y),
            Side::West => DVec2::new(b.min.x, mid.y),
        }))
    }
}

/// The doorstep reserved in front of an entrance line, round end included.
pub(crate) fn apron((door, start): (DVec2, DVec2)) -> Rect {
    let end = door + (start - door).normalize() * DOOR_LANDING;
    Rect::strip(door, end, 0.).expanded(PATH_RADIUS)
}
