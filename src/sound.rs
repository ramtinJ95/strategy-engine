use crate::{basis::Stream, terrain::Lattice};
use glam::{DVec2, DVec3, Vec2};
use serde::Deserialize;
use std::{collections::BTreeMap, f32::consts::TAU, sync::LazyLock};

const WEIGHT: f64 = 9810.;
pub(crate) const EAR: f32 = 0.5;
const TILE: f64 = 8.;
const FULL_DB: f64 = 94.;
const SLEW: f32 = 0.5;
const MASTER_SLEW: f32 = 20.;
const ROOM: f32 = 0.3;
const TOP: f32 = 0.45;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Band {
    hz: [f32; 2],
    calm: f64,
    rough: f64,
    lost_db_m: f64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recipe {
    efficiency: f64,
    bands: [Band; 4],
    perspective: Perspective,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Perspective {
    height: [f32; 2],
    gain: f32,
}

pub(crate) fn perspective(height: f32) -> f32 {
    let p = &SOUNDS.river.perspective;
    let t = ((height - p.height[0]) / (p.height[1] - p.height[0])).clamp(0., 1.);
    1. + (p.gain - 1.) * t
}
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Source {
    Low,
    Mid,
    High,
    Air,
    Rain,
    Roof,
    Wind,
    Day,
    Night,
    Step,
    Work,
    Impact,
    Break,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    source: Source,
    clips: Vec<String>,
    gain: f32,
    overlap: f64,
    gap: [f32; 2],
    cooldown: f32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sounds {
    river: Recipe,
    bindings: Vec<Binding>,
}
static SOUNDS: LazyLock<Sounds> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/sounds.json")).expect("assets/sounds.json")
});

#[derive(Clone, Copy, Debug)]
pub(crate) struct Water {
    at: DVec3,
    rough: f64,
    watts: f64,
}

impl Water {
    pub fn survey(grid: &Lattice, origin: DVec2, side: usize, out: &mut Vec<Self>) {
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
            rough: ((1. + watts / area).log10() / 4.).min(1.),
            watts,
        }));
    }
}

/// A complete, fixed-size snapshot: moving it onto the device cannot allocate.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Cue {
    pub serial: u64,
    pub gain: f32,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Levels {
    river: [f32; 4],
    ambient: [f32; 5],
    pub cues: [Cue; 4],
}
impl Levels {
    pub fn at(ear: DVec3, water: &[Water], share: f32) -> Self {
        let recipe = &SOUNDS.river;
        let mut heard = [0f64; 4];
        let full = 10f64.powf(FULL_DB / 10.) * 1e-12;
        for w in water {
            let far = ear.distance(w.at).hypot(TILE * 0.5);
            let spread = w.watts * recipe.efficiency / std::f64::consts::TAU / (far * far);
            for (sum, band) in heard.iter_mut().zip(&recipe.bands) {
                let part = band.calm + (band.rough - band.calm) * w.rough;
                *sum += spread * part * 10f64.powf(-band.lost_db_m * far / 10.);
            }
        }
        Self {
            river: heard.map(|h| (h / full).sqrt() as f32 * share),
            ..Self::default()
        }
    }

    /// Sample the actual weather every frame, not the cached water survey.
    pub fn weather(&mut self, env: crate::Environment, sheltered: bool, height: f32) {
        let now = env.sample();
        let rain = now.sky.rain;
        let wind = (now.wind.velocity.length() / 8.).min(1.5);
        let near = 1. / (1. + height.max(0.) / 90.);
        let outside = if sheltered { 0.2 } else { 1. };
        let hour = f32::from(env.minute()) / 60.;
        // Continuous dawn/dusk transitions, independent of held rendering light.
        let day = ((hour - 5.) / 2.).clamp(0., 1.) * ((21. - hour) / 3.).clamp(0., 1.);
        let quiet = (1. - rain).powi(2) / (1. + wind * wind);
        self.ambient = [
            rain.sqrt() * outside * near,
            if sheltered { rain.sqrt() * near } else { 0. },
            wind.powf(1.5) * outside * near,
            day * quiet * outside * near,
            (1. - day) * quiet * outside * near,
        ];
    }

    fn gain(&self, source: Source) -> f32 {
        match source {
            Source::Low => self.river[0],
            Source::Mid => self.river[1],
            Source::High => self.river[2],
            Source::Air => self.river[3],
            _ if (source as usize) < 9 => self.ambient[source as usize - 4],
            _ => self.cues[source as usize - 9].gain,
        }
    }

    pub fn report(&self) -> BTreeMap<&'static str, Option<f32>> {
        let mut power = [0f32; 6];
        for binding in &SOUNDS.bindings {
            let i = (binding.source as usize).saturating_sub(3);
            if i < power.len() {
                power[i] += (self.gain(binding.source) * binding.gain).powi(2);
            }
        }
        ["river", "rain", "roof", "wind", "day", "night"]
            .into_iter()
            .zip(power)
            .map(|(name, p)| (name, (p > 1e-10).then(|| 10. * p.log10())))
            .collect()
    }
}

/// PCM is parsed once on the ordinary thread. Only borrowed sample reads on
/// the device; no decoder, filesystem, heap growth or waiting in fill/next.
#[derive(Clone, Copy)]
struct Clip {
    pcm: &'static [u8],
    rate: f64,
}
impl Clip {
    fn load(name: &str) -> Self {
        macro_rules! bank { ($($n:literal),*) => { match name {
            $($n => include_bytes!(concat!("../assets/audio/", $n, ".wav")).as_slice(),)*
            _ => panic!("unknown embedded audio clip {name}"),
        } }; }
        let wav = bank!(
            "current", "brook", "rain", "roof", "wind", "night", "bird", "bird2", "step", "step2",
            "work", "work2", "impact", "break"
        );
        let mut at = 12;
        let mut rate = 0;
        while at + 8 <= wav.len() {
            let n = u32::from_le_bytes(wav[at + 4..at + 8].try_into().unwrap()) as usize;
            let data = &wav[at + 8..at + 8 + n];
            match &wav[at..at + 4] {
                b"fmt " => {
                    assert_eq!(&data[..4], &[1, 0, 1, 0], "mono PCM");
                    assert_eq!(&data[14..16], &[16, 0], "16-bit PCM");
                    rate = u32::from_le_bytes(data[4..8].try_into().unwrap());
                }
                b"data" => {
                    assert!(rate > 0 && n > 4);
                    return Self {
                        pcm: data,
                        rate: rate.into(),
                    };
                }
                _ => {}
            }
            at += 8 + n + n % 2;
        }
        panic!("no PCM in {name}")
    }
    fn len(self) -> f64 {
        (self.pcm.len() / 2) as f64
    }
    fn at(self, at: f64) -> f32 {
        let sample = |i: usize| {
            let i = (i.min(self.pcm.len() / 2 - 1)) * 2;
            f32::from(i16::from_le_bytes([self.pcm[i], self.pcm[i + 1]])) / 32768.
        };
        let i = at as usize;
        sample(i) + (sample(i + 1) - sample(i)) * at.fract() as f32
    }
}

struct Filter {
    feed: f32,
    back: [f32; 2],
    memory: [[f32; 4]; 2],
}
impl Filter {
    fn new([low, full]: [f32; 2], rate: f32) -> Option<Self> {
        let high = full.min(rate * TOP);
        if low >= high {
            return None;
        }
        let mid = (low * high).sqrt();
        let alpha = (TAU * mid / rate).sin() * (high - low) / (2. * mid);
        Some(Self {
            feed: alpha / (1. + alpha),
            back: [-2. * (TAU * mid / rate).cos(), 1. - alpha].map(|a| a / (1. + alpha)),
            memory: [[0.; 4]; 2],
        })
    }
    fn next(&mut self, mut x: f32) -> f32 {
        for [x1, x2, y1, y2] in &mut self.memory {
            let y = self.feed * (x - *x2) - self.back[0] * *y1 - self.back[1] * *y2;
            [*x1, *x2, *y1, *y2] = [x, *x1, y, *y1];
            x = y;
        }
        x
    }
}

struct Voice {
    binding: &'static Binding,
    clips: Vec<Clip>,
    chosen: usize,
    at: f64,
    gain: f32,
    lift: f32,
    filter: Option<Filter>,
    wait: u64,
    serial: Option<u64>,
    roll: Stream,
    played: u64,
}
impl Voice {
    fn new(binding: &'static Binding, slot: u32, rate: u32) -> Self {
        let band =
            ((binding.source as usize) < 4).then(|| SOUNDS.river.bands[binding.source as usize].hz);
        let clips: Vec<_> = binding.clips.iter().map(|name| Clip::load(name)).collect();
        let mut filter = band.and_then(|hz| Filter::new(hz, rate as f32));
        let muted = band.is_some() && filter.is_none();
        let mut power = 0f64;
        let mut count = 0;
        for clip in &clips {
            let count_here = (clip.len() * f64::from(rate) / clip.rate) as usize;
            for i in 0..count_here {
                let x = clip.at(i as f64 * clip.rate / f64::from(rate));
                let x = filter.as_mut().map_or(x, |f| f.next(x));
                power += f64::from(x * x);
                count += 1;
            }
        }
        let lift = if muted {
            0.
        } else {
            (power / count as f64).sqrt().max(1e-6).recip() as f32
        };
        Self {
            binding,
            clips,
            chosen: 0,
            at: 0.,
            gain: 0.,
            lift,
            filter: band.and_then(|hz| Filter::new(hz, rate as f32)),
            wait: if binding.gap[0] > 0. {
                u64::from(rate) * 7
            } else {
                0
            },
            serial: None,
            roll: Stream::new(7151, slot),
            played: 0,
        }
    }
    fn next(&mut self, levels: &Levels, master: f32, rate: u32, faults: &mut u32) -> f32 {
        let spot = self.binding.source as usize >= 9;
        let mut to = levels.gain(self.binding.source) * self.binding.gain;
        if spot {
            let cue = levels.cues[self.binding.source as usize - 9];
            if self.serial != Some(cue.serial) {
                let primed = self.serial.replace(cue.serial).is_some();
                // Consume even while muted/on cooldown: no delayed replay.
                // A newly opened/recovered device also starts at the present,
                // never with a cue retained from before it opened.
                if primed && master > 0. && self.wait == 0 && cue.gain > 0. {
                    self.chosen = self.roll.pick(self.clips.len() as u32) as usize;
                    self.at = 0.;
                    self.gain = to;
                    self.played += 1;
                    self.wait = (self.binding.cooldown * rate as f32) as u64;
                }
            }
            to = self.gain;
        }
        if !to.is_finite() {
            self.gain = 0.;
            if let Some(f) = &mut self.filter {
                f.memory = [[0.; 4]; 2];
            }
            *faults = faults.saturating_add(1);
            return 0.;
        }
        self.gain += (to - self.gain).clamp(-SLEW / rate as f32, SLEW / rate as f32);
        let clip = self.clips[self.chosen];
        if self.wait > 0 {
            self.wait -= 1;
            if !spot {
                return 0.;
            }
        }
        if self.at >= clip.len() {
            self.gain = 0.;
            return 0.;
        }
        let mut x = clip.at(self.at);
        let overlap = (self.binding.overlap * clip.rate).min(clip.len() * 0.25);
        if overlap > 0. && self.at >= clip.len() - overlap {
            let t = (self.at - (clip.len() - overlap)) / overlap;
            let blend = (0.5 - 0.5 * (std::f64::consts::PI * t).cos()) as f32;
            x = x * (1. - blend) + clip.at(self.at - (clip.len() - overlap)) * blend;
        }
        self.at += clip.rate / f64::from(rate);
        if self.at >= clip.len() && !spot {
            self.at = if overlap > 0. {
                overlap + (self.at - clip.len())
            } else {
                0.
            };
            if self.binding.gap[0] > 0. {
                let [a, b] = self.binding.gap;
                self.wait =
                    ((a + (b - a) * self.roll.pick(10000) as f32 / 10000.) * rate as f32) as u64;
                self.chosen = self.roll.pick(self.clips.len() as u32) as usize;
            }
        }
        let x = self.filter.as_mut().map_or(x, |f| f.next(x));
        x * self.lift * self.gain
    }
}

pub(crate) struct Mix {
    rate: u32,
    voices: Vec<Voice>,
    master: f32,
    faults: u32,
}
impl Mix {
    pub fn new(rate: u32) -> Self {
        assert!(rate > 0);
        Self {
            rate,
            voices: SOUNDS
                .bindings
                .iter()
                .enumerate()
                .map(|(i, b)| Voice::new(b, i as u32, rate))
                .collect(),
            master: 0.,
            faults: 0,
        }
    }
    pub fn faults(&self) -> u32 {
        self.faults
    }
    pub fn rate(&self) -> u32 {
        self.rate
    }
    pub fn triggers(&self) -> BTreeMap<&'static str, u64> {
        ["step", "work", "impact", "break"]
            .into_iter()
            .enumerate()
            .map(|(i, n)| {
                (
                    n,
                    self.voices
                        .iter()
                        .filter(|v| v.binding.source as usize == i + 9)
                        .map(|v| v.played)
                        .sum(),
                )
            })
            .collect()
    }
    pub fn pass(&mut self, levels: &Levels, master: f32, samples: u64) {
        // Exactly the same clocks, filters and event consumption as listening.
        for _ in 0..samples {
            self.next(levels, master, false);
        }
    }
    fn next(&mut self, levels: &Levels, master: f32, audible: bool) -> f32 {
        if !master.is_finite() {
            self.faults = self.faults.saturating_add(1);
            self.master = 0.;
            return 0.;
        }
        self.master += (master - self.master).clamp(
            -MASTER_SLEW / self.rate as f32,
            MASTER_SLEW / self.rate as f32,
        );
        let mut power = 0.;
        let sum: f32 = self
            .voices
            .iter_mut()
            .map(|v| {
                let x = v.next(levels, master, self.rate, &mut self.faults);
                power += v.gain * v.gain;
                x
            })
            .sum();
        if audible {
            (sum / (1. + power / (ROOM * ROOM)).sqrt()).tanh() * self.master
        } else {
            0.
        }
    }
    pub fn fill(&mut self, levels: &Levels, master: f32, out: &mut [f32]) {
        for x in out {
            *x = self.next(levels, master, true);
        }
    }
}

pub(crate) fn wav(rate: u32, samples: &[f32]) -> Vec<u8> {
    let bytes = samples.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + bytes as usize);
    out.extend(b"RIFF");
    out.extend((36 + bytes).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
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
fn samples_fade_resample_and_pass_without_replaying_muted_events() {
    let near = Levels {
        river: [0.2, 0.2, 0.1, 0.1],
        ..Levels::default()
    };
    for rate in [48000, 8000, 4000] {
        let mut a = Mix::new(rate);
        let mut b = Mix::new(rate);
        let mut out = vec![0.; rate as usize * 3];
        a.fill(&near, 0.8, &mut out);
        assert!(out.iter().all(|x| x.is_finite() && x.abs() < 0.95));
        assert!(out.iter().any(|x| x.abs() > 0.05));
        b.pass(&near, 0.8, out.len() as u64);
        let mut other = vec![0.; out.len()];
        a.fill(&Levels::default(), 0.8, &mut out);
        b.fill(&Levels::default(), 0.8, &mut other);
        assert_eq!(out, other);
        assert!(out[rate as usize * 2..].iter().all(|x| *x == 0.));
        // Master control is quick; source/camera transitions keep their own
        // slow slew. Full input still has headroom and volume scales last.
        let full = Levels {
            river: [2.; 4],
            ..Levels::default()
        };
        a.fill(&full, 1., &mut out);
        assert!(out.iter().all(|x| x.is_finite() && x.abs() < 1.));
        a.fill(&full, 0., &mut out);
        assert!(out[rate as usize / 10..].iter().all(|x| *x == 0.));
        let mut soft = vec![0.; out.len()];
        Mix::new(rate).fill(&full, 0.4, &mut soft);
        Mix::new(rate).fill(&full, 1., &mut out);
        let power = |xs: &[f32]| xs[rate as usize * 2..].iter().map(|x| x * x).sum::<f32>();
        assert!((7.9..8.1).contains(&(10. * (power(&out) / power(&soft)).log10())));
        let mut cue = Levels::default();
        cue.cues[0] = Cue {
            serial: 1,
            gain: 0.1,
        };
        a.fill(&cue, 0., &mut out);
        a.fill(&cue, 0.8, &mut out);
        assert_eq!(a.triggers()["step"], 0);
        cue.cues[0].serial = 2;
        a.fill(&cue, 0.8, &mut out);
        assert_eq!(a.triggers()["step"], 1);
        let mut recovered = Mix::new(rate);
        recovered.fill(&cue, 0.8, &mut out);
        assert_eq!(recovered.triggers()["step"], 0);
        let bad = Levels {
            river: [f32::NAN; 4],
            ..Levels::default()
        };
        a.fill(&bad, 1., &mut out);
        assert!(out.iter().all(|x| x.is_finite()) && a.faults() > 0);
    }
}

#[test]
fn rain_and_countryside_follow_weather_cover_and_distance() {
    let dry = crate::Environment::new(720).unwrap();
    let mut wet = dry;
    wet.hold(crate::environment::Quantity::Rain, Some(100))
        .unwrap();
    let mut open = Levels::default();
    open.weather(wet, false, 10.);
    let mut roof = Levels::default();
    roof.weather(wet, true, 10.);
    assert!(roof.ambient[0] < open.ambient[0] * 0.3 && roof.ambient[1] > 0.);
    open.weather(dry, false, 10.);
    assert_eq!(open.ambient[0], 0.);
    assert!(open.ambient[3] > 0.);
    open.weather(crate::Environment::new(0).unwrap(), false, 10.);
    assert!(open.ambient[4] > 0. && open.ambient[3] == 0.);
}
