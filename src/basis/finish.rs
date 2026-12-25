//! Built-in finish bytes shared by the assembly and mesh builders.
pub(crate) const PLAIN: u8 = 0;
pub(crate) const GRASS: u8 = 1;
pub(crate) const DIRT: u8 = 2;
pub(crate) const TILE: u8 = 3;
pub(crate) const STONE: u8 = 4;
pub(crate) const OAK: u8 = 5;
pub(crate) const WATER: u8 = 6;
pub(crate) const FLOORBOARDS: u8 = 7;
pub(crate) const FOLIAGE: u8 = 8;
pub(crate) const ROCK: u8 = 9;
pub(crate) const SCREE: u8 = 10;
pub(crate) const TIMBER: u8 = 11;
pub(crate) const PLASTER: u8 = 12;

/// Shows the light it stands by: a pane or a flame. Plain while that light
/// is out. Past the atlas's 128 codes; mirrored by GLOW in settlement.wgsl.
pub(crate) const GLOW: u8 = 131;

/// What a finish does to sight that meets it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Veil {
    Solid,
    /// Sight goes on through, thinned by this optical depth a metre.
    Thin(f64),
}

/// How sight fares in each surface. A pane or a flame lets it through whole,
/// leaves thin it out, anything else ends it.
pub(crate) fn veil(code: u8) -> Veil {
    match code {
        GLOW => Veil::Thin(0.),
        FOLIAGE => Veil::Thin(LEAVES),
        _ => Veil::Solid,
    }
}

/// Optical depth of a metre of leaves. A placeholder: about five metres of
/// crown hide a person.
const LEAVES: f64 = 0.6;

/// Metres per second per paint step. Mirrored by CURRENT_STEP in
/// settlement.wgsl current(); one byte spans about ±5 m/s around 128.
pub(crate) const CURRENT_STEP: f32 = 0.04;

/// Water paint carries the solved surface current (east, south) in red
/// and green and the vertex's depth shade (0 shallow, 255 deep) in blue.
pub(crate) fn water(current: glam::Vec2, deep: f32) -> [u8; 4] {
    let step = |v: f32| (128. + v / CURRENT_STEP).round().clamp(1., 255.) as u8;
    [
        step(current.x),
        step(current.y),
        (deep.clamp(0., 1.) * 255.).round() as u8,
        WATER,
    ]
}

pub(crate) const BUILTINS: &[(u8, &str)] = &[
    (PLAIN, "plain"),
    (GRASS, "grass"),
    (DIRT, "dirt"),
    (TILE, "tile"),
    (STONE, "stone"),
    (OAK, "oak"),
    (WATER, "water"),
    (FLOORBOARDS, "floorboards"),
    (FOLIAGE, "foliage"),
    (ROCK, "rock"),
    (SCREE, "scree"),
    (TIMBER, "timber"),
    (PLASTER, "plaster"),
];
