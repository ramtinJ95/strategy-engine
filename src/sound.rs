//! What the valley sounds like, worked out from the world itself.
//!
//! Three plain steps, with no device and no wall clock in any of them:
//! [`Water`] is where water loses its fall, read from the solved river;
//! [`Levels`] is how loud each band of it reaches a listener; [`Mix`] turns
//! levels into samples with noise shaped by assets/sounds.json. Whoever
//! owns a device plays what the mix makes, and a test or `--drive` asks the
//! same mix for the same samples.
use crate::{generate::Stream, terrain::Lattice};
use glam::{DVec2, DVec3, Vec2};
use serde::Deserialize;
use std::{collections::BTreeMap, f32::consts::TAU, sync::LazyLock};

/// Weight of a cubic metre of water, in newtons.
const WEIGHT: f64 = 9810.;
/// How far over the ground a listener is, as a share of how much of it the
/// picture shows.
pub(crate) const EAR: f32 = 0.5;
/// Water is gathered into tiles this many metres wide.
const TILE: f64 = 8.;
/// The sound level that fills the output, in dB over the threshold of
/// hearing.
const FULL_DB: f64 = 94.;
/// The most a band's gain moves in a second, as a share of full output. A
/// jump of the camera is heard as a fade.
const SLEW: f32 = 0.5;
/// The loudness the whole mix nears but never passes, as a share of full
/// output. Peaks of noise reach about four times as high.
const ROOM: f32 = 0.3;
/// The highest pitch a voice makes, as a share of the sample rate. Its filter
/// is steady only below half of it.
const TOP: f32 = 0.45;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Band {
    /// The pitches the noise lies between.
    hz: [f32; 2],
    /// This band's share of the sound of still-flowing water, and of a fall.
    calm: f64,
    rough: f64,
    /// What the air and the ground take from it over each metre.
    lost_db_m: f64,
}

/// How strongly a sound comes and goes by itself, and over how long.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Swell {
    depth: f32,
    seconds: Vec<f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recipe {
    seed: u32,
    /// The share of the power the source loses that becomes sound.
    efficiency: f64,
    swell: Swell,
    bands: Vec<Band>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sounds {
    river: Recipe,
}

static SOUNDS: LazyLock<Sounds> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/sounds.json")).expect("assets/sounds.json")
});

/// One tile of flowing water: where it lies, and the power its water loses
/// on the way through, in watts. That is its weight times its flow times its
/// drop, so faster, deeper and steeper water are all louder, and a lake is
/// silent.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Water {
    at: DVec3,
    area: f64,
    watts: f64,
}

impl Water {
    /// Read the square of land from `origin`, `side` metres wide, from its
    /// grid. The grid reaches a metre past it, so tiles do not depend on how
    /// the land is cut up.
    pub fn survey(grid: &Lattice, origin: DVec2, side: usize, out: &mut Vec<Self>) {
        // The level of the water at a place, where there is any.
        let level = |p| {
            let (bed, water) = grid.sample(p);
            let water = water.filter(|w| w.depth > 0.)?;
            Some((f64::from(bed) + f64::from(water.depth), water))
        };
        let mut tiles = BTreeMap::<[i64; 2], (DVec3, f64, f64)>::new();
        for (j, i) in (0..side).flat_map(|j| (0..side).map(move |i| (j, i))) {
            let p = origin + DVec2::new(i as f64, j as f64);
            let Some((top, water)) = level(p) else {
                continue;
            };
            let speed = f64::from(water.current.length());
            let along = water.current.normalize_or(Vec2::ZERO).as_dvec2();
            let fall = |step: DVec2| {
                let at = |p| level(p).map_or(top, |(top, _)| top);
                (at(p - step) - at(p + step)) * 0.5
            };
            let slope = along.dot(DVec2::new(fall(DVec2::X), fall(DVec2::Y)));
            let watts = WEIGHT * f64::from(water.depth) * speed * slope.max(0.);
            let tile = (p / TILE).floor().as_i64vec2().to_array();
            let (sum, area, power) = tiles.entry(tile).or_default();
            *sum += DVec3::new(p.x, top, p.y);
            *area += 1.;
            *power += watts;
        }
        out.extend(tiles.into_values().map(|(sum, area, watts)| Self {
            at: sum / area,
            area,
            watts,
        }));
    }

    /// 0 where water slides, 1 where it falls apart, from the watts each
    /// square metre loses.
    fn rough(&self) -> f64 {
        ((1. + self.watts / self.area).log10() / 4.).min(1.)
    }
}

/// How loud each band of each source is at the listener, as shares of full
/// output.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Levels {
    river: Vec<f32>,
}

impl Levels {
    /// The sound of `water` at an ear, with `share` of its own strength.
    pub fn at(ear: DVec3, water: &[Water], share: f32) -> Self {
        let recipe = &SOUNDS.river;
        let river = recipe.bands.iter().map(|band| {
            let heard: f64 = (water.iter())
                .map(|w| {
                    // A tile is no point: nobody stands closer than its size.
                    let far = ear.distance(w.at).hypot(TILE * 0.5);
                    let part = band.calm + (band.rough - band.calm) * w.rough();
                    // Sound from the ground spreads over half a sphere.
                    let spread = w.watts * recipe.efficiency / (std::f64::consts::TAU * far * far);
                    spread * part * 10f64.powf(-band.lost_db_m * far / 10.)
                })
                .sum();
            // From watts a square metre to a share of full output.
            let full = 10f64.powf(FULL_DB / 10.) * 1e-12;
            (heard / full).sqrt() as f32 * share
        });
        Self {
            river: river.collect(),
        }
    }

    /// Each source's level in dB below full output; none where it is silent.
    pub fn report(&self) -> BTreeMap<&'static str, Option<f32>> {
        let sum = self.river.iter().map(|g| g * g).sum::<f32>().sqrt();
        BTreeMap::from([("river", (sum > 1e-5).then(|| 20. * sum.log10()))])
    }
}

/// Noise between two pitches, at an even loudness of 1.
struct Voice {
    noise: Stream,
    /// Feed and feedback of a two-pole band-pass filter that the noise goes
    /// through twice, and what each pass remembers: the last two samples in
    /// and out.
    feed: f32,
    back: [f32; 2],
    memory: [[f32; 4]; 2],
    /// Brings the noise that is left to a loudness of 1.
    lift: f32,
    gain: f32,
}

impl Voice {
    /// The part of a band that this rate can carry, if it can carry any.
    fn new(seed: u32, slot: u32, [low, full]: [f32; 2], rate: f32) -> Option<Self> {
        let high = full.min(rate * TOP);
        if low >= high {
            return None;
        }
        let mid = (low * high).sqrt();
        let alpha = (TAU * mid / rate).sin() * (high - low) / (2. * mid);
        let back = [-2. * (TAU * mid / rate).cos(), 1. - alpha].map(|a| a / (1. + alpha));
        // White noise of ±1 has a power of 1/3, spread to half the rate. Two
        // passes let through a quarter of pi of the filter's width. A band
        // that is cut short keeps the loudness of the part that is left.
        let through = TAU / 8. * (full - low) / (rate / 2.) / 3.;
        Some(Self {
            noise: Stream::new(seed, slot),
            feed: alpha / (1. + alpha),
            back,
            memory: [[0.; 4]; 2],
            lift: through.sqrt().recip(),
            gain: 0.,
        })
    }

    fn next(&mut self) -> f32 {
        let mut x = self.noise.pick(1 << 16) as f32 / (1 << 15) as f32 - 1.;
        for [x1, x2, y1, y2] in &mut self.memory {
            let y = self.feed * (x - *x2) - self.back[0] * *y1 - self.back[1] * *y2;
            [*x1, *x2, *y1, *y2] = [x, *x1, y, *y1];
            x = y;
        }
        x * self.lift
    }
}

/// The running mix. The same levels in the same order make the same samples.
pub(crate) struct Mix {
    rate: u32,
    sample: u64,
    /// A voice for each band, but for those the rate can't carry.
    river: Vec<Option<Voice>>,
    swell: Vec<f32>,
    master: f32,
    faults: u32,
}

impl Mix {
    pub fn new(rate: u32) -> Self {
        let recipe = &SOUNDS.river;
        let voices = recipe.bands.iter().zip(0..);
        let mut roll = Stream::new(recipe.seed, u32::MAX);
        Self {
            rate,
            sample: 0,
            river: voices
                .map(|(band, slot)| Voice::new(recipe.seed, slot, band.hz, rate as f32))
                .collect(),
            swell: (recipe.swell.seconds.iter())
                .map(|_| roll.pick(1000) as f32 / 1000.)
                .collect(),
            master: 0.,
            faults: 0,
        }
    }

    /// How many samples of a voice were no number, and were left out.
    pub fn faults(&self) -> u32 {
        self.faults
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Let `samples` go by unheard, on the way to these levels.
    pub fn pass(&mut self, levels: &Levels, master: f32, samples: u64) {
        let step = SLEW * samples as f32 / self.rate as f32;
        let toward = |from: f32, to: f32| from + (to - from).clamp(-step, step);
        for (i, voice) in self.river.iter_mut().enumerate() {
            let Some(voice) = voice else { continue };
            voice.gain = toward(voice.gain, levels.river.get(i).copied().unwrap_or(0.));
        }
        self.master = toward(self.master, master);
        self.sample += samples;
    }

    /// Play on, on the way from the levels before to these.
    pub fn fill(&mut self, levels: &Levels, master: f32, out: &mut [f32]) {
        let step = SLEW / self.rate as f32;
        let toward = |from: f32, to: f32| from + (to - from).clamp(-step, step);
        let swell = &SOUNDS.river.swell;
        for out in out {
            let now = self.sample as f64 / f64::from(self.rate);
            self.sample += 1;
            let waves = self.swell.iter().zip(&swell.seconds);
            let wave: f32 = waves
                .map(|(from, long)| (((now / long).fract() as f32 + from) * TAU).sin())
                .sum();
            let breath = 1. + swell.depth * wave / swell.seconds.len() as f32;
            let (mut sum, mut power) = (0., 0.);
            for (i, voice) in self.river.iter_mut().enumerate() {
                let Some(voice) = voice else { continue };
                let to = levels.river.get(i).copied().unwrap_or(0.);
                voice.gain = toward(voice.gain, to);
                let sound = voice.next() * voice.gain;
                if !sound.is_finite() {
                    // One bad number would stay in the filter for good.
                    (voice.memory, voice.gain) = Default::default();
                    self.faults = self.faults.saturating_add(1);
                    continue;
                }
                sum += sound;
                power += voice.gain * voice.gain;
            }
            self.master = toward(self.master, master);
            // Loud water is turned down as a whole. What few peaks are left
            // lean on the ceiling instead of breaking through it. The volume
            // comes last, so it does as much at a fall as on calm water.
            let over = power / (ROOM * ROOM);
            *out = (sum * breath / (1. + over).sqrt()).tanh() * self.master;
        }
    }
}

/// One channel of samples as a 16-bit WAV file.
pub(crate) fn wav(rate: u32, samples: &[f32]) -> Vec<u8> {
    let bytes = samples.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + bytes as usize);
    out.extend(b"RIFF");
    out.extend((36 + bytes).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    // Plain samples, one channel.
    out.extend(1u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * 2).to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(bytes.to_le_bytes());
    let whole = samples
        .iter()
        .map(|s| (s.clamp(-1., 1.) * 32767.).round() as i16);
    out.extend(whole.flat_map(i16::to_le_bytes));
    out
}

#[test]
fn a_jump_of_the_camera_is_heard_as_a_fade_and_the_same_way_each_time() {
    let near = Levels {
        river: vec![0.2, 0.2, 0.1, 0.1],
    };
    let away = Levels::default();
    let rate = 48_000;
    let play = |then: &Levels| {
        let mut mix = Mix::new(rate);
        let mut out = vec![0.; 3 * rate as usize];
        let (first, rest) = out.split_at_mut(rate as usize);
        mix.fill(&near, 0.8, first);
        mix.fill(then, 0.8, rest);
        out
    };
    let (stays, leaves) = (play(&near), play(&away));
    assert!(leaves == play(&away));
    let loudest = |s: &[f32]| s.iter().fold(0f32, |m, s| m.max(s.abs()));
    let jump = |s: &[f32]| s.windows(2).fold(0f32, |m, p| m.max((p[1] - p[0]).abs()));
    assert!(loudest(&stays) > 0.1 && jump(&leaves) <= jump(&stays));
    // Water far louder than the output can play keeps the shape of its noise,
    // also on a device too slow for the higher bands.
    let even = |level| Levels {
        river: vec![level; 4],
    };
    for rate in [rate, 8000, 4000] {
        let mut mix = Mix::new(rate);
        let mut loud = vec![0.; 3 * rate as usize];
        mix.fill(&even(2.), 1., &mut loud);
        assert!(loud.iter().all(|s| s.is_finite()) && mix.faults() == 0);
        let high = loud.iter().filter(|s| s.abs() > 0.9).count();
        assert!(loudest(&loud) > 0.3 && high < loud.len() / 100, "{rate}");
        // Volume 0.4 is 8 dB under full volume, however loud the water. Both
        // volumes are reached by the last second.
        let mut soft = vec![0.; loud.len()];
        Mix::new(rate).fill(&even(2.), 0.4, &mut soft);
        let power = |s: &[f32]| s[2 * rate as usize..].iter().map(|s| s * s).sum::<f32>();
        let under = 10. * (power(&loud) / power(&soft)).log10();
        assert!((7.0..9.).contains(&under), "{rate}: {under}");
        // A level that is no number is silent and counted, and then over.
        mix.fill(&even(f32::NAN), 1., &mut loud);
        assert!(loud.iter().all(|s| *s == 0.) && mix.faults() > 0);
        mix.fill(&even(2.), 1., &mut loud);
        assert!(loudest(&loud) > 0.3, "{rate}");
    }
    // Ten milliseconds on it has hardly changed; within a second it is gone.
    let at = rate as usize;
    let off = |i: usize| (stays[i] - leaves[i]).abs();
    assert!((at..at + 480).all(|i| off(i) < 0.05));
    assert_eq!(loudest(&leaves[2 * at..]), 0.);
}
