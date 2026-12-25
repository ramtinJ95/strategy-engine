//! Shared primitives under every subsystem: physical constants, the seeded
//! stream, short lists, segment projection and paint. Nothing here depends
//! on the rest of the crate.
use glam::{DVec2, DVec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub(crate) mod finish;

/// The side of a streamed region, in metres.
pub(crate) const REGION_SIDE: i32 = 48;

/// The level every unsupported road and site stands on.
pub const GROUND: &str = "ground";

/// The sentinel site id returned when a ray or sight cast hits terrain relief.
pub(crate) const TERRAIN: &str = "$terrain";

/// Every joint along a line lies on this grid, so neighbouring pieces
/// share one exact number for the edge between them: every sum and half
/// of a grid value is exact, in memory and in a saved plan. A kit keeps
/// its tower size and opening width on twice the grid, so their halves
/// land on it.
pub(crate) const JOINT: f64 = 1. / 64.;

/// How close two points of the road network are to count as one.
pub(crate) const EPS: f64 = 1e-8;

pub(crate) const ROAD_RADIUS: f64 = 1.0;
pub(crate) const CART_WIDTH: f64 = 1.2;
pub(crate) const MAX_CART_POINTS: usize = 32;
pub(crate) const PATH_RADIUS: f64 = 0.5;
pub(crate) const DOOR_LANDING: f64 = 1.5;
pub(crate) const SETBACK: f64 = PATH_RADIUS + 0.25;

/// A walker's width, and one's with a load.
pub(crate) const WIDTH: f64 = 0.6;
pub(crate) const LOADED_WIDTH: f64 = 0.8;
pub(crate) const HEIGHT: f64 = 1.8;
/// The body every resident is drawn with; load recipes are authored on it.
pub(crate) const BODY: DVec3 = DVec3::new(WIDTH, HEIGHT, WIDTH);

/// The raised floor of a building over its plot.
pub(crate) const FLOOR: f32 = 0.18;
/// 4 cm above the raised floor, for the rug.
pub(crate) const BODY_CLEARANCE: f64 = FLOOR as f64 + 0.04;
pub(crate) const MAX_BODY_HEIGHT: f64 = 3.;

/// Red, green, blue and a finish code.
pub(crate) type Paint = [u8; 4];

/// A colour and the finish it is painted on, by name.
#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct Pigment(u8, u8, u8, String);

impl Pigment {
    /// Its paint, with the finish `code` finds for its name.
    pub(crate) fn paint(
        &self,
        code: impl FnOnce(&str) -> Result<u8, String>,
    ) -> Result<Paint, String> {
        let Pigment(r, g, b, finish) = self;
        Ok([*r, *g, *b, code(finish)?])
    }
}

/// What a kit registry calls one of its entries and what its kit states, as
/// labels and values.
#[cfg(feature = "viewer")]
#[derive(Clone)]
pub(crate) struct Variant {
    pub name: String,
    pub facts: Vec<(&'static str, String)>,
}

/// What a route leg rides on. A native ribbon follows the relief, and a
/// cart road is a native ribbon that also takes a cart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Ribbon {
    Graded,
    Native,
    Cart,
    /// None: open ground.
    Open,
}

impl Ribbon {
    pub(crate) fn follows_relief(self) -> bool {
        self != Self::Graded
    }
}

/// Where `p` falls along the segment from `a` to `b`: 0 at `a`, 1 at `b`.
/// NaN on a segment of no length.
pub(crate) fn segment_fraction(p: DVec2, a: DVec2, b: DVec2) -> f64 {
    let delta = b - a;
    ((p - a).dot(delta) / delta.length_squared()).clamp(0., 1.)
}

/// The point of the segment from `a` to `b` nearest to `p`.
pub(crate) fn segment_project(p: DVec2, a: DVec2, b: DVec2) -> DVec2 {
    a + (b - a) * segment_fraction(p, a, b)
}

/// A walk over the lattice of metres lifted by `lift` over `height`, out
/// to `half` metres from the middle. Along a straight segment the height is
/// linear until it crosses a cell edge (integer x or z) or the fixed
/// diagonal (integer x-z), so it is split there, not at a sampling interval
/// that can miss a crest.
pub(crate) fn lattice_profile(
    points: Vec<DVec3>,
    lift: f64,
    half: i32,
    mut height: impl FnMut(DVec2) -> Result<f64, String>,
) -> Result<Vec<DVec3>, String> {
    let mut path = vec![points[0]];
    let mut cuts = Vec::new();
    let range = f64::from(half);
    for pair in points.windows(2) {
        let [a, b] = [pair[0], pair[1]].map(|p| DVec2::new(p.x, p.z));
        cuts.clear();
        for (start, end, limit) in [
            (a.x, b.x, half),
            (a.y, b.y, half),
            (a.x - a.y, b.x - b.y, 2 * half),
        ] {
            let lo = (start.min(end).floor() as i32 + 1).max(-limit);
            let hi = (start.max(end).ceil() as i32 - 1).min(limit);
            for k in lo..=hi {
                let t = (f64::from(k) - start) / (end - start);
                if t > 1e-14 && t < 1. - 1e-14 && a.lerp(b, t).abs().max_element() <= range + 1e-9 {
                    cuts.push(t);
                }
            }
        }
        cuts.sort_unstable_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-13);
        let mut last_flat = None;
        for t in cuts.iter().copied().chain([1.]) {
            let p = if t == 1. {
                pair[1]
            } else {
                let at = a.lerp(b, t);
                DVec3::new(at.x, lift + height(at)?, at.y)
            };
            // Skip redundant cuts in the pass and outside the hills.
            if p.y == lift && path.last().unwrap().y == lift && t != 1. {
                last_flat = Some(p);
                continue;
            }
            let add_flat = p.y != lift && last_flat.is_some();
            if path.len() + 1 + usize::from(add_flat) > 4096 {
                return Err("terrain profile exceeds 4096 points".into());
            }
            if p.y != lift
                && let Some(flat) = last_flat.take()
            {
                path.push(flat);
            }
            path.push(p);
        }
    }
    Ok(path)
}

/// Where a foot at station `s` stands on a tread running from station
/// `top` to `bottom`, kept `inset` clear of the riser at each edge. A
/// `flush` top meets the landing above and keeps no inset there.
pub(crate) fn tread_station(s: f64, [top, bottom]: [f64; 2], inset: f64, flush: bool) -> f64 {
    let top = if flush { top } else { top + inset };
    s.clamp(top, bottom - inset)
}

/// A `Copy` handle on an entry of a list loaded once: the entry's place in
/// the list, written and read as the entry's name. `$list` is the loaded
/// list of `$item`s or why it failed to load, `$getter` reads an entry's
/// name and `$unknown` refuses a name the list lacks.
macro_rules! catalog {
    ($handle:ident: $item:ty, $list:expr, $getter:ident = |$entry:ident| $name:expr, |$wanted:ident| $unknown:expr) => {
        impl $handle {
            pub(crate) fn named($wanted: &str) -> Result<Self, String> {
                let list: Result<&'static [$item], String> = $list;
                let list = list?;
                (list.iter().position(|$entry| $name == $wanted))
                    .map(|i| Self(i as _))
                    .ok_or_else(|| $unknown)
            }

            fn entry(self) -> &'static $item {
                let list: Result<&'static [$item], String> = $list;
                &list.expect("a named entry was loaded")[usize::from(self.0)]
            }

            pub fn $getter(self) -> &'static str {
                let $entry = self.entry();
                $name
            }
        }

        impl From<$handle> for String {
            fn from(handle: $handle) -> Self {
                handle.$getter().into()
            }
        }

        impl TryFrom<String> for $handle {
            type Error = String;
            fn try_from(name: String) -> Result<Self, String> {
                Self::named(&name)
            }
        }
    };
}
pub(crate) use catalog;

/// SplitMix64. Freeze the integer stream rather than depending on a
/// library's default RNG or on iteration order. Each plot and prop owns a
/// stream.
pub(crate) struct Stream(u64);

impl Stream {
    pub(crate) fn new(seed: u32, slot: u32) -> Self {
        Self((u64::from(seed) << 32) | u64::from(slot))
    }

    /// The stream of whatever has this id.
    pub(crate) fn named(seed: u32, id: &str) -> Self {
        let slot = (id.bytes()).fold(0x811c_9dc5_u32, |h, b| {
            (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
        });
        Self::new(seed, slot)
    }

    /// The stream of whatever has this name at this place.
    pub(crate) fn at(name: &str, at: DVec2) -> Self {
        let seed = at.to_array().map(f64::to_bits);
        let bytes = name
            .bytes()
            .chain(seed.into_iter().flat_map(u64::to_le_bytes));
        Self(bytes.fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        }))
    }

    fn mix(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^ (x >> 31)
    }

    pub(crate) fn next(&mut self) -> u32 {
        self.mix() as u32
    }

    pub(crate) fn pick(&mut self, count: u32) -> u32 {
        ((u64::from(self.next()) * u64::from(count)) >> 32) as u32
    }

    /// A fraction in 0..1.
    pub(crate) fn roll(&mut self) -> f32 {
        (self.mix() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub(crate) fn within(&mut self, reach: f32) -> f32 {
        (self.roll() * 2. - 1.) * reach
    }
}

/// A short list that keeps a recipe `Copy`. Reads and writes a JSON array.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Few<T, const N: usize> {
    len: u8,
    items: [T; N],
}

impl<T: Copy + Default, const N: usize> Default for Few<T, N> {
    fn default() -> Self {
        Self {
            len: 0,
            items: [T::default(); N],
        }
    }
}

impl<T, const N: usize> Few<T, N> {
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl<T, const N: usize> std::ops::Deref for Few<T, N> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.items[..usize::from(self.len)]
    }
}

impl<T: Copy + Default, const N: usize> TryFrom<&[T]> for Few<T, N> {
    type Error = String;
    fn try_from(items: &[T]) -> Result<Self, String> {
        let mut few = Self::default();
        if items.len() > N {
            return Err(format!("at most {N} entries"));
        }
        few.items[..items.len()].copy_from_slice(items);
        few.len = items.len() as u8;
        Ok(few)
    }
}

impl<T: Serialize, const N: usize> Serialize for Few<T, N> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        (**self).serialize(s)
    }
}

impl<T: Copy + Default, const N: usize> Few<T, N> {
    // Stop at the first entry past N and say what the list holds.
    pub(crate) fn read<'de, D: serde::Deserializer<'de>>(
        d: D,
        limit: &'static str,
    ) -> Result<Self, D::Error>
    where
        T: Deserialize<'de>,
    {
        struct Visit<T, const N: usize>(&'static str, std::marker::PhantomData<T>);
        impl<'de, T: Copy + Default + Deserialize<'de>, const N: usize> serde::de::Visitor<'de>
            for Visit<T, N>
        {
            type Value = Few<T, N>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                write!(f, "a list of at most {N} entries")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let mut few = Few::default();
                while let Some(item) = seq.next_element()? {
                    if usize::from(few.len) == N {
                        return Err(serde::de::Error::custom(self.0));
                    }
                    few.items[usize::from(few.len)] = item;
                    few.len += 1;
                }
                Ok(few)
            }
        }
        d.deserialize_seq(Visit::<T, N>(limit, std::marker::PhantomData))
    }
}
