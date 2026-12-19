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
