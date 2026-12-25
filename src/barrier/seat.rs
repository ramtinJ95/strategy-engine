//! How one barrier piece stands on the ground under its plot. The seat
//! follows from the plot, the kit and the finished land alone, so every
//! consumer that loads a piece finds the same one.
use super::{Piece, Seating};
use crate::{Site, basis::lattice_profile, spatial::Bounds};
use glam::{DVec2, DVec3};

/// Ground a piece meets, in metres from the height its courses start at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Seat {
    /// The height the courses start at, over the middle of the plot.
    pub level: f32,
    /// The ground at the plot's corners, in the order of `Bounds::corners`.
    pub corners: [f32; 4],
    /// The ground at the middle of the line, where a raked panel bends.
    pub mid: f32,
    /// The highest and the lowest ground under the piece, from its courses:
    /// from the rakes of a panel that follows the ground, else from `level`.
    pub high: f32,
    pub low: f32,
}

impl Seat {
    /// Level ground.
    pub(crate) fn level(level: f32) -> Self {
        Self {
            level,
            corners: [0.; 4],
            mid: 0.,
            high: 0.,
            low: 0.,
        }
    }

    pub(crate) fn flat(&self) -> bool {
        self.low == 0. && self.high == 0. && self.corners == [0.; 4]
    }

    /// The ground at the two ends of a plot whose line runs along `axis`,
    /// midway across it. Neighbours share the corners at their joint and so
    /// agree on its height.
    pub(crate) fn ends(&self, axis: usize) -> [f32; 2] {
        let [a, b, c, d] = self.corners;
        if axis == 0 {
            [(a + d) * 0.5, (b + c) * 0.5]
        } else {
            [(a + b) * 0.5, (d + c) * 0.5]
        }
    }

    /// Seat a barrier piece on `height`. None for any other site.
    pub(crate) fn on(
        site: &Site,
        mut height: impl FnMut(DVec2) -> Result<f64, String>,
    ) -> Result<Option<Self>, String> {
        let Some(barrier) = &site.barrier else {
            return Ok(None);
        };
        let plot = site.parcel(0.);
        let ground = under(plot.bounds(), &mut height)?;
        let mut corners = [0.; 4];
        for (at, p) in corners.iter_mut().zip(plot.corners()) {
            *at = height(p)?;
        }
        let axis = site.line_axis();
        let raked = barrier.piece == Piece::Panel
            && matches!(barrier.kit.kit().seating, Some(Seating::Follows { .. }));
        let highest = ground.iter().fold(f64::NEG_INFINITY, |y, p| y.max(p.y));
        // A raked panel runs straight from each joint to its middle.
        let mid = height(site.center)?;
        let [lo, hi] = [
            [corners[0], [corners[3], corners[1]][axis]],
            [corners[2], [corners[1], corners[3]][axis]],
        ]
        .map(|[a, b]| (a + b) * 0.5);
        let level = if raked { (lo + hi) * 0.5 } else { highest };
        let off = |p: &DVec3| {
            let along = (DVec2::new(p.x, p.z)[axis] - site.center[axis]) / site.size[axis] * 2.;
            let base = if !raked {
                level
            } else if along < 0. {
                mid + (mid - lo) * along
            } else {
                mid + (hi - mid) * along
            };
            p.y - base
        };
        Ok(Some(Self {
            level: level as f32,
            corners: corners.map(|y| (y - level) as f32),
            mid: (mid - level) as f32,
            high: ground.iter().map(off).fold(0., f64::max) as f32,
            low: ground.iter().map(off).fold(0., f64::min) as f32,
        }))
    }

    /// Whether the piece may stand on this ground by the limits of its kit.
    pub(crate) fn check(&self, id: &str, site: &Site) -> Result<(), String> {
        let Some(barrier) = &site.barrier else {
            return Ok(());
        };
        let kit = barrier.kit.kit();
        let Some(seating) = kit.seating else {
            return Ok(());
        };
        let [slope, bow, fall] = match seating {
            Seating::Steps { fall } => [f32::INFINITY, fall, fall],
            Seating::Follows { slope, bow, fall } => [slope, bow, fall],
        };
        // A hair of tolerance keeps single precision off the limits.
        let over = |drop: f32, limit: f32| drop > limit + 1e-3;
        let name = barrier.kit.name();
        match barrier.piece {
            Piece::Opening if over(self.high - self.low, kit.opening.rise) => Err(format!(
                "gate {id} is on too steep a slope: the ground changes {:.2} m within it, more than its kit's {} m",
                self.high - self.low,
                kit.opening.rise
            )),
            Piece::Tower if over(-self.low, fall) => Err(format!(
                "tower {id} is on too steep a slope: the ground falls {:.2} m under it, more than the {fall} m a {name} tower takes",
                -self.low
            )),
            Piece::Panel => {
                let axis = site.line_axis();
                let [a, b] = self.ends(axis);
                let rake =
                    (self.mid - a).abs().max((b - self.mid).abs()) * 2. / site.size[axis] as f32;
                if over(rake, slope) || over(self.high.max(-self.low), bow) {
                    return Err(format!(
                        "{id} is on too steep a slope for a {name} panel: the ground climbs {rake:.2} m in 1 m and leaves the panel by {:.2} m",
                        self.high.max(-self.low)
                    ));
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

/// Ground points that hold the extremes of the land, and of the land less
/// any straight rake, over `area`: every lattice point in it, and its edge
/// at each corner and facet cut.
pub(crate) fn under(
    area: Bounds,
    mut height: impl FnMut(DVec2) -> Result<f64, String>,
) -> Result<Vec<DVec3>, String> {
    let [a, b, c, d] = area.corners();
    let line = [a, b, c, d, a]
        .into_iter()
        .map(|p| Ok(DVec3::new(p.x, height(p)?, p.y)))
        .collect::<Result<_, String>>()?;
    // The whole map and any window onto it share one lattice of metres.
    let mut points = lattice_profile(line, 0., i32::MAX / 4, &mut height)?;
    for x in a.x.ceil() as i32..=c.x.floor() as i32 {
        for z in a.y.ceil() as i32..=c.y.floor() as i32 {
            let p = DVec2::new(x.into(), z.into());
            points.push(DVec3::new(p.x, height(p)?, p.y));
        }
    }
    Ok(points)
}
