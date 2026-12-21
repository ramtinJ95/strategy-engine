//! Defensive lines as data. A kit in `assets/barriers.json` names its
//! palette, the plot of each piece and the courses of a straight section;
//! a site carries one barrier piece of one kit.
use crate::geometry::Paint;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::LazyLock};

/// The kit a line uses when its command names none.
pub(crate) const DEFAULT_KIT: &str = "stone";

pub(crate) fn default_kit() -> String {
    DEFAULT_KIT.into()
}

pub(crate) fn is_default_kit(kit: &str) -> bool {
    kit == DEFAULT_KIT
}

/// A loaded kit, stored by its place in the kit file and written by name,
/// so every site keeps the size it had before kits were data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KitName(u8);

impl KitName {
    pub(crate) fn named(name: &str) -> Result<Self, String> {
        let kits = kits()?;
        let index = kits
            .iter()
            .position(|(n, _)| n == name)
            .ok_or_else(|| format!("unknown barrier kit {name:?}"))?;
        Ok(Self(index as u8))
    }

    pub fn name(self) -> &'static str {
        &kits().expect("a named kit was loaded")[usize::from(self.0)].0
    }

    pub(crate) fn kit(self) -> &'static Kit {
        &kits().expect("a named kit was loaded")[usize::from(self.0)].1
    }
}

impl Serialize for KitName {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for KitName {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let name = String::deserialize(d)?;
        Self::named(&name).map_err(serde::de::Error::custom)
    }
}

/// One piece of a defensive line, built from a named kit.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Barrier {
    /// A kit from assets/barriers.json.
    #[schemars(with = "String")]
    pub kit: KitName,
    pub piece: Piece,
    /// Closed leaves cut only the crossing through this opening.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Piece {
    /// A straight run of the section between towers and openings.
    Panel,
    /// A square tower at the corner of a line.
    Tower,
    /// A gated bay whose leaves can close over one straight road.
    Opening,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Kit {
    palette: Palette,
    pub panel: Panel,
    pub tower: Tower,
    pub opening: Opening,
    pub section: Vec<Layer>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Panel {
    pub thickness: f64,
    /// Shortest and longest panel in whole metres.
    pub length: [u8; 2],
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Tower {
    pub size: f64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Opening {
    /// Along the line.
    pub width: f64,
    /// Across the line, along the road.
    pub depth: f64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Role {
    Footing,
    Body,
    Trim,
    Cap,
    Timber,
    Roof,
    Leaf,
    LeafShade,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Palette {
    footing: Pigment,
    body: Pigment,
    trim: Pigment,
    cap: Pigment,
    timber: Pigment,
    roof: Pigment,
    leaf: Pigment,
    leaf_shade: Pigment,
}

#[derive(Debug, Deserialize)]
struct Pigment(u8, u8, u8, String);

/// Section layers in local metres, drawn in order along the panel.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Layer {
    /// A full-length block centred at height y.
    Course {
        y: f32,
        height: f32,
        depth: f32,
        paint: Role,
    },
    /// Sloped footing faces from the toe (height, half depth) up to the
    /// shoulder, closed at both ends.
    Batter {
        toe: [f32; 2],
        shoulder: [f32; 2],
        paint: Role,
    },
    /// Repeated pieces on bays of about `spacing` metres.
    Bays { spacing: f32, pieces: Vec<BayPiece> },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BayPiece {
    pub y: f32,
    pub width: Width,
    pub height: f32,
    pub depth: f32,
    pub paint: Role,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Width {
    Metres(f32),
    /// A fraction of the bay.
    Share(f32),
}

impl Kit {
    pub(crate) fn paint(&self, role: Role) -> Paint {
        let p = &self.palette;
        let Pigment(r, g, b, finish) = match role {
            Role::Footing => &p.footing,
            Role::Body => &p.body,
            Role::Trim => &p.trim,
            Role::Cap => &p.cap,
            Role::Timber => &p.timber,
            Role::Roof => &p.roof,
            Role::Leaf => &p.leaf,
            Role::LeafShade => &p.leaf_shade,
        };
        [
            *r,
            *g,
            *b,
            crate::finish_code(finish).expect("finish checked when the kit loads"),
        ]
    }

    fn check(&self) -> Result<(), String> {
        let p = &self.palette;
        for Pigment(.., finish) in [
            &p.footing,
            &p.body,
            &p.trim,
            &p.cap,
            &p.timber,
            &p.roof,
            &p.leaf,
            &p.leaf_shade,
        ] {
            crate::finish_code(finish)?;
        }
        let [short, long] = self.panel.length;
        if short < 2 || long < short {
            return Err("panel lengths must be at least 2 m, shortest first".into());
        }
        if !(self.panel.thickness > 0. && self.tower.size > 0. && self.opening.width > 0.) {
            return Err("panel, tower and opening sizes must be positive".into());
        }
        Ok(())
    }
}

static KITS: LazyLock<Result<Vec<(String, Kit)>, String>> = LazyLock::new(|| {
    let kits: BTreeMap<String, Kit> =
        serde_json::from_str(include_str!("../assets/barriers.json")).map_err(|e| e.to_string())?;
    if kits.len() > usize::from(u8::MAX) {
        return Err("at most 255 barrier kits".into());
    }
    for (name, kit) in &kits {
        kit.check().map_err(|e| format!("kit {name}: {e}"))?;
    }
    Ok(kits.into_iter().collect())
});

fn kits() -> Result<&'static [(String, Kit)], String> {
    KITS.as_deref()
        .map_err(|e| format!("assets/barriers.json: {e}"))
}
