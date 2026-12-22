//! Races: open channels that take river water at an intake, carry it
//! under a rotor and return it to the river at an outfall downstream. The
//! fall between the two ends drives a uniform flow. A race is cut into the
//! ground as one more bed of the earthwork pass and writes its own depth
//! and current into the lattice the river uses, so water queries, rotors
//! and the rendered surface all read it.
use super::{Lattice, Sample};
use crate::kit::Race;
use glam::{DVec2, IVec2};

pub(super) struct Channel {
    /// Centreline from the intake to the outfall.
    pub path: Vec<DVec2>,
    stations: Vec<f64>,
    /// Water surface at the intake and at the outfall.
    surface: [f64; 2],
    pub depth: f64,
    /// Mean velocity along the path, m/s.
    speed: f32,
    discharge_lps: f32,
}

impl Channel {
    /// Uniform flow by Manning's formula on the mean fall, never more
    /// than the river carries at the intake.
    fn new(path: Vec<DVec2>, surface: [f64; 2], race: &Race, intake_lps: f32) -> Self {
        let mut stations = vec![0.];
        for leg in path.windows(2) {
            stations.push(stations.last().unwrap() + leg[0].distance(leg[1]));
        }
        let width = f64::from(race.width_cm) / 100.;
        let depth = f64::from(race.depth_cm) / 100.;
        let slope = ((surface[0] - surface[1]) / stations.last().unwrap()).max(0.);
        let area = width * depth;
        let radius = area / (width + 2. * depth);
        let uniform = radius.powf(2. / 3.) * slope.sqrt() / f64::from(race.roughness);
        let speed = uniform.min(f64::from(intake_lps) / 1000. / area);
        Self {
            path,
            stations,
            surface,
            depth,
            speed: speed as f32,
            discharge_lps: (speed * area * 1000.) as f32,
        }
    }

    /// Stations of the path's knots, from the intake.
    pub fn stations(&self) -> &[f64] {
        &self.stations
    }

    /// The water surface at a station, falling evenly along the path.
    pub fn surface_at(&self, station: f64) -> f64 {
        let t = station / self.stations.last().unwrap();
        self.surface[0] + (self.surface[1] - self.surface[0]) * t.clamp(0., 1.)
    }

    /// Station, distance and unit direction of flow at the point of the
    /// centreline nearest to `p`.
    pub fn nearest(&self, p: DVec2) -> (f64, f64, DVec2) {
        let mut best = (0., f64::INFINITY, DVec2::ZERO);
        for (leg, start) in self.path.windows(2).zip(&self.stations) {
            let run = leg[1] - leg[0];
            let length = run.length();
            let t = ((p - leg[0]).dot(run) / (length * length)).clamp(0., 1.);
            let distance = p.distance(leg[0] + run * t);
            if distance < best.1 {
                best = (start + t * length, distance, run / length);
            }
        }
        best
    }

    /// The water this race holds over ground `h` at `p`: its own where it
    /// stands, or a signed depth that clips the shoreline on its banks.
    pub fn water(&self, p: DVec2, h: f32) -> Sample {
        let (station, _, along) = self.nearest(p);
        let depth = (self.surface_at(station) - f64::from(h)) as f32;
        if depth > 0. {
            Sample {
                depth,
                current: along.as_vec2() * self.speed,
                wetness: 1.,
                discharge_lps: self.discharge_lps,
            }
        } else {
            Sample {
                depth,
                ..Sample::default()
            }
        }
    }
}

impl Lattice {
    fn wet(&self, p: IVec2) -> Option<(DVec2, f64, f32)> {
        let q = p.as_dvec2() - self.origin;
        let side = (self.stride - 1) as f64;
        if q.min_element() < 0. || q.max_element() > side {
            return None;
        }
        let i = q.y as usize * self.stride + q.x as usize;
        let s = self.water.as_ref()?[i];
        (s.depth > 0.).then(|| {
            (
                p.as_dvec2(),
                f64::from(self.heights[i] + s.depth),
                s.discharge_lps,
            )
        })
    }

    /// The race for a rotor whose hub stands over `hub` and whose paddles
    /// pass along `run` at their lowest point. It runs straight under the
    /// wet arc of the paddles and half a metre on, then to the nearest
    /// river water beyond each end; the higher end is the intake. None if
    /// no river lies within reach on both sides.
    pub(super) fn race(
        &self,
        hub: DVec2,
        run: DVec2,
        [radius, dip]: [f64; 2],
        race: &Race,
    ) -> Option<Channel> {
        let half = (radius * radius - (radius - dip).powi(2)).sqrt() + 0.5;
        let reach = f64::from(race.reach_m);
        let ends = [hub - run * half, hub + run * half];
        let around = hub.round().as_ivec2();
        let span = reach.ceil() as i32;
        let pick = |side: f64, end: DVec2| {
            (-span..=span)
                .flat_map(|z| (-span..=span).map(move |x| around + IVec2::new(x, z)))
                .filter_map(|p| self.wet(p))
                .filter(|(p, ..)| (*p - hub).dot(run) * side >= half && p.distance(hub) <= reach)
                .min_by(|a, b| a.0.distance(end).total_cmp(&b.0.distance(end)))
        };
        let (before, after) = (pick(-1., ends[0])?, pick(1., ends[1])?);
        let (intake, outfall, path) = if before.1 >= after.1 {
            (before, after, vec![before.0, ends[0], ends[1], after.0])
        } else {
            (after, before, vec![after.0, ends[1], ends[0], before.0])
        };
        Some(Channel::new(path, [intake.1, outfall.1], race, intake.2))
    }
}
