//! Fit a rigid foundation and a short walk on the baked terrain. Neither
//! the land nor its halo changes when the plot moves or a page reloads.
use super::{Map, Navigation, Reads, routes};
use crate::{
    Site,
    geometry::Foundation,
    regions::navigation::Approach,
    spatial::{Bounds, Frame, Rect},
    terrain::Field,
};
use glam::{DVec2, DVec3, Vec3Swizzles};

const PATH_WIDTH: f64 = 2. * routes::PATH_RADIUS;

impl Navigation {
    /// Preserve a clear aim at full precision. Only nudge out of an
    /// obstruction, in half-metre steps within the pointer's footprint.
    /// The viewer can predict this from its window; the worker repeats
    /// it on the full neighbourhood for both preview and commit.
    pub(in crate::regions) fn snap_site<'a>(
        &self,
        site: &mut Site,
        neighbours: impl Iterator<Item = &'a Site>,
    ) {
        let area = site.setback().expanded(3.);
        let nearby: Vec<_> = neighbours
            .flat_map(|other| {
                [
                    Some(other.setback()),
                    other.high_crown.then(|| other.crown_envelope().into()),
                ]
            })
            .flatten()
            .filter(|b| b.crowds(area))
            .collect();
        static STEPS: std::sync::LazyLock<Vec<DVec2>> = std::sync::LazyLock::new(|| {
            let mut offsets: Vec<_> = (-5..=5)
                .flat_map(|x| (-5..=5).map(move |z| DVec2::new(x as f64, z as f64) * 0.5))
                .collect();
            offsets.sort_by(|a, b| a.length_squared().total_cmp(&b.length_squared()));
            offsets
        });
        let at = site.center;
        for &offset in STEPS.iter() {
            site.center = at + offset;
            let reserved = site.setback();
            if !nearby.iter().any(|b| b.crowds(reserved))
                && !self.roads().any(|(_, road)| site.crosses(road))
            {
                return;
            }
        }
        site.center = at;
    }
}

const MAX_GRADE: f64 = 0.25;

impl Map<'_> {
    fn surface_line(&mut self, points: &[DVec2]) -> Result<Vec<DVec3>, String> {
        let line = points
            .iter()
            .map(|&at| Ok(DVec3::new(at.x, self.height(at)?, at.y)))
            .collect::<Result<_, String>>()?;
        Field::profile_with(line, 0., self.sim.side / 2, |p| self.height(p))
    }

    fn relief_range(&mut self, plot: Rect) -> Result<(f64, f64), String> {
        // The clipped facets attain their extrema at enclosed lattice
        // samples or at an edge (including each cell's diagonal cut).
        let [a, b, c, d] = plot.corners();
        let mut low = f64::INFINITY;
        let mut high = f64::NEG_INFINITY;
        let mut include = |y: f64| {
            low = low.min(y);
            high = high.max(y);
        };
        for p in self.surface_line(&[a, b, c, d, a])? {
            include(p.y);
        }
        let around = plot.bounds();
        for x in around.min.x.ceil() as i32..=around.max.x.floor() as i32 {
            for z in around.min.y.ceil() as i32..=around.max.y.floor() as i32 {
                let at = DVec2::new(x.into(), z.into());
                if plot.contains(at) {
                    include(self.height(at)?);
                }
            }
        }
        Ok((low, high))
    }

    /// Whether any water lies under a plot at any angle. The water query
    /// moves an upright square, so a turned plot is walked in metre lanes,
    /// whose corners reach at most 21 cm past its edge.
    pub(super) fn wet_plot(&mut self, plot: Rect) -> Result<bool, String> {
        if plot.frame == Frame::UPRIGHT {
            let at = plot.center();
            return (&mut *self).wet(at, at, plot.size());
        }
        let Bounds { min, max } = plot.local;
        let lanes = (max.y - min.y).ceil().max(1.);
        let half = (max.y - min.y) / lanes * 0.5;
        let inset = half.min((max.x - min.x) * 0.5);
        for lane in 0..lanes as u32 {
            let y = min.y + half * (2. * f64::from(lane) + 1.);
            let [a, b] = [min.x + inset, max.x - inset].map(|x| plot.frame.world(DVec2::new(x, y)));
            if (&mut *self).wet(a, b, DVec2::splat(2. * half))? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn foundation(&mut self, site: &crate::PlacedSite) -> Result<Foundation, String> {
        let pads = site.model.footings(site);
        let mut low = f64::INFINITY;
        let mut high = f64::NEG_INFINITY;
        for &pad in &pads {
            if self.wet_plot(pad)? {
                return Err("site footprint would enter the river".into());
            }
            let (a, b) = self.relief_range(pad)?;
            low = low.min(a);
            high = high.max(b);
        }
        if high - low > 1. {
            return Err("site too steep for a level foundation".into());
        }
        // Bury at most 10 cm of the 14 cm stone lip at the high edge.
        let (door, outside) = site.entrance().expect("building");
        let n = (outside - door).normalize();
        let level = (high - 0.10).max(self.height(door)?);
        // A projecting apron is part of the level landing. Start the
        // descent beyond it, without extending it out to detached feet.
        let sill = pads
            .iter()
            .filter(|pad| pad.expanded(routes::PATH_RADIUS).contains(door))
            .flat_map(|pad| pad.corners())
            .map(|corner| (corner - door).dot(n))
            .fold(0., f64::max);
        let mut base = Foundation {
            elevation: level,
            bottom: low - 0.1,
            steps: 1,
            drop: 0.,
            sill,
            pads: pads.into(),
        };
        for steps in 1..=7 {
            let toe = door + n * base.landing(steps);
            let ground = self.height(toe)?;
            let elevation = level.max(ground);
            let fall = elevation - ground;
            // Level ground read off two facets differs by a rounding: that
            // is no riser for a carrier to climb.
            let drop = if fall < 1e-9 { 0. } else { fall } / f64::from(steps);
            // Leave room under the loaded body for the last quarter
            // metre of rising path before the first riser.
            if drop <= 0.155 && elevation - low <= 1. {
                base.elevation = elevation;
                base.steps = steps;
                base.drop = drop;
                // On a cross slope the downhill corner of a tread can
                // be lower than both the sill and its centreline landing.
                let (side, _) = self.relief_range(base.stairs((door, outside)))?;
                base.bottom = low.min(ground).min(side) - 0.1;
                return Ok(base);
            }
        }
        Err("door needs too many steps".into())
    }

    /// The way from a door on a foundation, `line` through it, by its steps
    /// and its path if that can be laid here.
    pub(super) fn approach(
        &mut self,
        base: Foundation,
        line: (DVec2, DVec2),
        path: Option<&[DVec2]>,
    ) -> Result<Approach, String> {
        for pair in path.unwrap_or_default().windows(2) {
            if (&mut *self).wet(pair[0], pair[1], DVec2::splat(PATH_WIDTH))? {
                return Err("path would cross water".into());
            }
        }
        let made = self.steps(base, line, path)?;
        if (made.walk[made.landing..].windows(2))
            .any(|p| (p[1].y - p[0].y).abs() > MAX_GRADE * p[0].xz().distance(p[1].xz()) + 1e-8)
        {
            return Err("path to the road is too steep".into());
        }
        Ok(made)
    }

    /// The same way where it is laid already.
    pub(super) fn steps(
        &mut self,
        base: Foundation,
        (door, outside): (DVec2, DVec2),
        path: Option<&[DVec2]>,
    ) -> Result<Approach, String> {
        // The steps stand without a path at their foot.
        let Some(path) = path else {
            let walk = base.walk(door, (outside - door).normalize());
            return Ok(Approach {
                landing: walk.len() - 1,
                walk: walk.into(),
                paint: Box::new([]),
                base,
            });
        };
        let mut paint = Vec::new();
        let mut missing = None;
        let result = crate::terrain::paint_ribbon(
            path,
            PATH_WIDTH,
            None, // A door approach is routed around every deck.
            |nw| {
                let mut points = [DVec3::ZERO; 4];
                for (p, d) in points
                    .iter_mut()
                    .zip([DVec2::ZERO, DVec2::X, DVec2::ONE, DVec2::Y])
                {
                    let at = nw + d;
                    match self.height(at) {
                        Ok(y) => *p = DVec3::new(at.x, y, at.y),
                        Err(e) => {
                            missing = Some(e);
                            return None;
                        }
                    }
                }
                Some(points)
            },
            |face| paint.push(face.map(|p| p.as_vec3())),
        );
        if let Some(e) = missing {
            return Err(e);
        }
        result?;
        let mut walk = base.walk(path[0], (path[1] - path[0]).normalize());
        let landing = walk.len() - 1;
        let toe = walk[landing].xz();
        let mut ground = vec![toe];
        ground.extend(
            path[1..]
                .iter()
                .copied()
                .skip_while(|p| p.distance(toe) <= crate::network::EPS),
        );
        let ground = self.surface_line(&ground)?;
        walk.extend_from_slice(&ground[1..]);
        Ok(Approach {
            base,
            walk: walk.into(),
            landing,
            paint: paint.into(),
        })
    }
}
