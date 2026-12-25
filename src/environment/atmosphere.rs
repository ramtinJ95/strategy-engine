//! What the light, the air, the lamps and the wind do at one instant, as
//! the renderer and sight read them.
use super::Environment;
use glam::{Vec2, Vec3};
use std::f32::consts::TAU;

/// Metres a second.
pub(crate) const RAIN_FALL: f32 = 16.;

/// Derived inputs for one instant, independent of any camera or renderer.
#[derive(Clone, Copy)]
pub(crate) struct Snapshot {
    pub light: Light,
    /// Linear scale of the whole picture.
    pub exposure: f32,
    pub air: Air,
    pub lamps: Lamps,
    pub sky: Sky,
    pub wind: Wind,
}

/// What of an instant lengthens or shortens sight. The air's own numbers are
/// the renderer's, so what is lost in mist on the picture is lost here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Seeing {
    /// Of the sky and the sun or moon together, on open ground.
    pub light: f64,
    /// Extinction per metre, and that of the mist at the lowest ground.
    pub(super) haze: f64,
    pub(super) mist: f64,
    /// The level the mist lies on.
    pub lowest: f64,
    pub lamps: Lamps,
}

impl Seeing {
    /// Optical depth of the air between two points.
    pub fn depth(&self, a: glam::DVec3, b: glam::DVec3) -> f64 {
        // Mist thins evenly to nothing at twice its scale height, which holds
        // as much as the renderer's exponential and needs no `exp`.
        let end = 2. * f64::from(Air::VALLEY.mist_height);
        let under = |y: f64| {
            let h = (y - self.lowest).min(end);
            h - h.max(0.) * h.max(0.) / (2. * end)
        };
        let share = if (b.y - a.y).abs() < 1e-3 {
            (1. - (a.y - self.lowest).max(0.) / end).max(0.)
        } else {
            (under(b.y) - under(a.y)) / (b.y - a.y)
        };
        a.distance(b) * (self.haze + self.mist * share)
    }
}

/// What the weather does now, each from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Sky {
    /// How hard it rains.
    pub rain: f32,
    /// How wet the ground is that the rain reaches.
    pub wet: f32,
    /// How the rain leans that falls, or that wet the ground last: metres
    /// east and south per metre of fall.
    pub lean: Vec2,
}

/// How the lamps burn now: each through its own hours, or all at one level.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Lamps {
    pub(super) time: f32,
    pub(super) held: Option<f32>,
}

impl Lamps {
    /// Minutes over which a town lights up, one lamp after another, and
    /// those a single lamp takes to reach full strength.
    const SPREAD: f32 = 40.;
    const KINDLE: f32 = 4.;

    /// Strength of a lamp lit from one civil minute until another, where 1
    /// is full. Its `lead` in 0..1 places it among those of the same hours.
    pub fn level(self, [from, until]: [u16; 2], lead: f32) -> f32 {
        self.held.unwrap_or_else(|| self.burns([from, until], lead))
    }

    /// The same by its hours alone, however bright the lamps are held.
    pub fn burns(self, [from, until]: [u16; 2], lead: f32) -> f32 {
        let day = |minutes: f32| minutes.rem_euclid(1440.);
        let since = day(self.time - f32::from(from) - lead * Self::SPREAD);
        let left = day(f32::from(until) - f32::from(from)) - since;
        (since.min(left) / Self::KINDLE).clamp(0., 1.)
    }
}

/// The wind over the whole valley. What a gust makes of it at one place is
/// the renderer's to work out (`wind_at` in settlement.wgsl).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Wind {
    /// Where it goes, east and south, in metres a second.
    pub velocity: Vec2,
    /// The share of that by which gusts strengthen and lulls weaken it.
    pub gusts: f32,
}

impl Wind {
    /// Metres a second at 100 %.
    pub(crate) const FULL: f32 = 8.;
    /// Where it comes from when it starts out of still air, in degrees.
    const PREVAILING: f32 = 240.;

    pub(super) fn blowing(share: f32, from: f32) -> Vec2 {
        let (x, z) = from.to_radians().sin_cos();
        Vec2::new(-x, z) * (share * Self::FULL)
    }

    pub(super) fn share(self) -> f32 {
        self.velocity.length() / Self::FULL
    }

    pub(super) fn from(self) -> f32 {
        if self.velocity == Vec2::ZERO {
            return Self::PREVAILING;
        }
        let from = (-self.velocity.x).atan2(self.velocity.y);
        from.to_degrees().rem_euclid(360.)
    }
}

/// The direction points towards the source. Keep its original scale: both
/// projections and the shader normalize independently, just as at noon.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Light {
    pub direction: Vec3,
    pub direct: Vec3,
    pub ambient: Vec3,
}

impl Default for Light {
    fn default() -> Self {
        Self::NOON
    }
}

/// The light some minutes before and after noon.
struct Fade {
    from_noon: f32,
    direct: Vec3,
    ambient: Vec3,
    /// Of the source over the horizon, in degrees. Kept at 15 or more, so
    /// no shadow reaches further than the land loaded around the picture.
    elevation: f32,
}

const fn fade(from_noon: f32, direct: [f32; 3], ambient: [f32; 3], elevation: f32) -> Fade {
    Fade {
        from_noon,
        direct: Vec3::from_array(direct),
        ambient: Vec3::from_array(ambient),
        elevation,
    }
}

/// From mid-afternoon to midnight, and backwards to mid-morning. Open level
/// ground gets darker from every key to the next. The sky takes over from a
/// low sun; the sun hands over to the moon at its lowest and dimmest.
const FADE: [Fade; 7] = [
    fade(240., [0.80, 0.58, 0.32], [0.35, 0.38, 0.47], 28.),
    fade(300., [0.66, 0.46, 0.27], [0.28, 0.30, 0.41], 19.),
    fade(345., [0.52, 0.22, 0.07], [0.22, 0.22, 0.31], 15.),
    fade(390., [0.26, 0.155, 0.12], [0.16, 0.17, 0.26], 15.),
    fade(435., [0.125, 0.15, 0.20], [0.135, 0.15, 0.22], 20.),
    fade(540., [0.14, 0.165, 0.21], [0.078, 0.092, 0.13], 36.),
    fade(720., [0.135, 0.16, 0.205], [0.052, 0.062, 0.092], 50.),
];

// Provisional linear colours. Not an astronomical model.
impl Light {
    /// Minutes either side of noon between the authored keys.
    const ARC: f32 = 120.;
    const MORNING: Self = Self {
        direction: Vec3::new(-0.56, 1., 0.96),
        direct: Vec3::new(0.86, 0.73, 0.53),
        ambient: Vec3::new(0.40, 0.46, 0.58),
    };
    pub const NOON: Self = Self {
        direction: Vec3::new(-0.65, 1., 0.42),
        direct: Vec3::new(0.93, 0.79, 0.54),
        ambient: Vec3::new(0.44, 0.49, 0.60),
    };
    const AFTERNOON: Self = Self {
        direction: Vec3::new(-1.10, 1., 0.16),
        direct: Vec3::new(0.88, 0.72, 0.48),
        ambient: Vec3::new(0.41, 0.46, 0.56),
    };

    /// The light by the clock alone, one continuous day. Between 10:00 and
    /// 14:00 it runs through the authored keys. Outside them `FADE` dims it
    /// into the night and back, while its source goes on round the land at a
    /// steady pace: the sun until it is low, then the moon from there.
    pub(super) fn clear(time: f32) -> Self {
        const DAY: f32 = 1440.;
        let from_noon = (time - f32::from(Environment::NOON)).abs();
        let half = if time < f32::from(Environment::NOON) {
            Self::MORNING
        } else {
            Self::AFTERNOON
        };
        if from_noon <= Self::ARC {
            return Self::NOON.mix(half, from_noon / Self::ARC);
        }
        let heading = |light: Self| light.direction.x.atan2(light.direction.z);
        let [start, end] = [heading(Self::AFTERNOON), heading(Self::MORNING)];
        let since = (time - f32::from(Environment::NOON) - Self::ARC).rem_euclid(DAY);
        let turned = since / (DAY - 2. * Self::ARC);
        let bearing = start + (end - TAU - start) * turned;
        let edge = Fade {
            from_noon: Self::ARC,
            direct: half.direct,
            ambient: half.ambient,
            elevation: half.direction.normalize().y.asin().to_degrees(),
        };
        let next = FADE.iter().position(|key| from_noon <= key.from_noon);
        let next = next.expect("the last key is midnight");
        let (a, b) = (next.checked_sub(1).map_or(&edge, |i| &FADE[i]), &FADE[next]);
        let t = (from_noon - a.from_noon) / (b.from_noon - a.from_noon);
        let elevation = a.elevation + (b.elevation - a.elevation) * t;
        let (x, z) = bearing.sin_cos();
        Self {
            direction: Vec3::Y + Vec3::new(x, 0., z) / elevation.to_radians().tan(),
            direct: a.direct.lerp(b.direct, t),
            ambient: a.ambient.lerp(b.ambient, t),
        }
    }

    fn mix(self, other: Self, t: f32) -> Self {
        Self {
            direction: self.direction.lerp(other.direction, t),
            direct: self.direct.lerp(other.direct, t),
            ambient: self.ambient.lerp(other.ambient, t),
        }
    }

    /// Linear scale applied to every lit pixel before the tone map. The eye
    /// adapts toward an authored key illuminance (luminance on open level
    /// ground): light at or above the key keeps the painted palette as
    /// authored, and dimmer light is partly lifted, so dusk and moonlight
    /// keep readable mid-tones without matching noon.
    pub(crate) fn exposure(self) -> f32 {
        // Just below the morning and afternoon keys.
        const KEY: f32 = 0.9;
        // Fraction of the illuminance ratio the eye makes up, in log terms.
        const ADAPTATION: f32 = 0.4;
        // Moonlight stays visibly night.
        const MAX_EXPOSURE: f32 = 1.35;
        let illuminance = luminance(self.ambient) + self.heating();
        (KEY / illuminance).powf(ADAPTATION).clamp(1., MAX_EXPOSURE)
    }

    /// Luminance the direct key delivers to open level ground.
    pub(super) fn heating(self) -> f32 {
        luminance(self.direct) * self.direction.normalize_or_zero().y.max(0.)
    }

    /// The share of the authored mist that stands in this light. Mist forms
    /// as the direct light stops warming the ground and burns off as it
    /// climbs: none from mid-morning to mid-afternoon, all of it at dusk.
    pub(crate) fn mist(self) -> f32 {
        // Full moonlight delivers about 0.15.
        let t = ((self.heating() - 0.16) / (0.4 - 0.16)).clamp(0., 1.);
        1. - t * t * (3. - 2. * t)
    }

    /// Linear radiance the air scatters toward a viewer looking along
    /// `forward`: part of the sky and the direct key, and more of the key
    /// when the view runs toward a low source. Fully hazed surfaces, land
    /// and water alike, take this colour.
    pub(crate) fn scatter(self, forward: Vec3) -> Vec3 {
        // Fraction of the incoming light the air sends on.
        const ALBEDO: f32 = 0.6;
        // Extra share of the key toward a source on the horizon.
        const FORWARD: f32 = 0.5;
        let source = self.direction.normalize_or_zero();
        let flat = |v: Vec3| Vec3::new(v.x, 0., v.z).normalize_or_zero();
        let toward = flat(forward).dot(flat(source)).max(0.).powi(4);
        let elevation = source.y.max(0.);
        ALBEDO * (self.ambient + self.direct * (elevation + FORWARD * toward * (1. - elevation)))
    }
}

pub(super) fn luminance(rgb: Vec3) -> f32 {
    rgb.dot(Vec3::new(0.2126, 0.7152, 0.0722))
}

/// Authored air for every scene: haze over view depth and a mist layer
/// pooled at the scene's lowest ground. Colours come from the light keys.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Air {
    /// Extinction per metre of view depth behind the camera target.
    pub haze: f32,
    /// Extinction per metre at the lowest ground, with all the mist standing.
    pub mist: f32,
    /// Height in metres over which the mist thins by a factor of e.
    pub mist_height: f32,
}

impl Air {
    pub(crate) const VALLEY: Self = Self {
        haze: 0.002,
        // Keeps moonlit grass 20 luma levels above moon shadow.
        mist: 0.025,
        mist_height: 2.5,
    };

    /// How much thicker rain makes the haze.
    pub(super) fn veil(rain: f32) -> f32 {
        1. + 2.5 * rain
    }
}

#[test]
fn daylight_mist_burns_off_by_mid_morning_and_returns_at_dusk() {
    let mist = |minute| Environment::new(minute).unwrap().light().mist();
    assert_eq!(mist(420), 1.);
    for minute in 600..=840 {
        assert_eq!(mist(minute), 0., "{minute}");
    }
    assert_eq!(mist(1080), 1.);
    assert_eq!(mist(0), 1.);
}

#[test]
fn daylight_snapshot_matches_authored_keys_and_midpoint() {
    let morning = Light {
        direction: Vec3::new(-0.56, 1., 0.96),
        direct: Vec3::new(0.86, 0.73, 0.53),
        ambient: Vec3::new(0.40, 0.46, 0.58),
    };
    let noon = Light {
        direction: Vec3::new(-0.65, 1., 0.42),
        direct: Vec3::new(0.93, 0.79, 0.54),
        ambient: Vec3::new(0.44, 0.49, 0.60),
    };
    let afternoon = Light {
        direction: Vec3::new(-1.10, 1., 0.16),
        direct: Vec3::new(0.88, 0.72, 0.48),
        ambient: Vec3::new(0.41, 0.46, 0.56),
    };
    // Pin the original 11:00 rounding, independently of the mix operation.
    let bits = |v: [u32; 3]| Vec3::from_array(v.map(f32::from_bits));
    let eleven = Light {
        direction: bits([0xbf1a_e148, 0x3f80_0000, 0x3f30_a3d7]),
        direct: bits([0x3f65_1eb8, 0x3f42_8f5c, 0x3f08_f5c2]),
        ambient: bits([0x3ed7_0a3e, 0x3ef3_3334, 0x3f17_0a3e]),
    };
    for (minute, expected) in [(600, morning), (660, eleven), (720, noon), (840, afternoon)] {
        assert_eq!(Environment::new(minute).unwrap().sample().light, expected);
    }
}

#[test]
fn daylight_stays_inside_the_measured_arc() {
    assert_eq!(Environment::default().light(), Light::NOON);
    assert_eq!(Environment::new(600).unwrap().light(), Light::MORNING);
    assert_eq!(Environment::new(840).unwrap().light(), Light::AFTERNOON);
    for minute in 600..=840 {
        let light = Environment::new(minute).unwrap().light();
        let endpoint = if minute < 720 {
            Light::MORNING
        } else {
            Light::AFTERNOON
        };
        let t = f32::from(minute.abs_diff(720)) / 120.;
        let noon = Light::NOON;
        assert_eq!(light.direction, noon.direction.lerp(endpoint.direction, t));
        assert_eq!(light.direct, noon.direct.lerp(endpoint.direct, t));
        assert_eq!(light.ambient, noon.ambient.lerp(endpoint.ambient, t));
        let elevation = light.direction.normalize().y.asin().to_degrees();
        assert!(
            (41.97..=52.27).contains(&elevation),
            "{minute}: {elevation}"
        );
    }
}

#[test]
fn the_light_falls_into_the_night_and_turns_one_way_round() {
    let at = |m: u16| Environment::new(m).unwrap().sample();
    let ground = |m| at(m).exposure * (luminance(at(m).light.ambient) + at(m).light.heating());
    let mut turned = 0.;
    for m in 0..1440 {
        let next = (m + 1) % 1440;
        let (a, b) = (at(m).light, at(next).light);
        let heading = |l: Light| l.direction.x.atan2(l.direction.z);
        let turn = (heading(a) - heading(b)).rem_euclid(TAU).to_degrees();
        assert!((0.05..0.5).contains(&turn), "{m}: {turn}");
        turned += turn;
        assert!(luminance(a.direct) > 0.05, "{m}");
        assert!(b.direct.abs_diff_eq(a.direct, 0.007), "{m}");
        let lowest = 14.99f32.to_radians().sin();
        assert!(a.direction.normalize().y >= lowest, "{m}");
        // The authored arc about noon is not strictly ordered.
        if m.abs_diff(720) > 120 && next.abs_diff(720) > 120 {
            let darker = ground(m) - ground(next);
            assert!(if m < 720 { darker <= 0. } else { darker >= 0. }, "{m}");
        }
    }
    assert!((turned - 360.).abs() < 0.1, "{turned}");
    let dusk = at(1050).light.direct;
    assert!(dusk.x > 2. * dusk.z);
}
