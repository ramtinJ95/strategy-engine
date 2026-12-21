//! Towed rigid bodies, named. Each is parts in metres: the origin is the
//! middle of the axle on the ground, +Z points along the shafts to the
//! puller. A crew with cargo tows the vehicle its road kind names.
use super::villagers::{Arms, Part, VILLAGERS, check_parts};
use super::{Deserialize, LazyLock};
use crate::routes::Ribbon;
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Vehicle {
    /// The road kind it is towed on.
    pub road: Ribbon,
    /// Straight-line distance from the axle to the puller's grip.
    pub hitch: f64,
    /// The villager hold that grips the shafts.
    pub hold: String,
    /// Where each puller stands, [across, along] the body in metres from
    /// the hitch point. A crew fills these before anyone walks alongside.
    pub grips: Vec<[f64; 2]>,
    /// How far from the road centre the rest of a crew walks beside it.
    pub beside: f64,
    pub parts: Vec<Part>,
    pub bed: Bed,
    /// Farthest any vertex reaches from the grip, measured from the built
    /// body and every packed load at kit load.
    #[serde(skip)]
    pub reach: f32,
    /// How far its body trails behind the puller, measured the same way.
    #[serde(skip)]
    pub length: f64,
}

/// Loads are packed in rows and layers on the bed, never past its edges.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Bed {
    /// Centre of the bed floor.
    pub at: [f32; 3],
    /// Inner width and length.
    pub size: [f32; 2],
    /// The most copies of one load the bed holds.
    pub most: u8,
}

/// Keyed by name. The key order is the template order.
pub(crate) struct Vehicles(pub BTreeMap<String, Vehicle>);

pub(crate) static VEHICLES: LazyLock<Vehicles> = LazyLock::new(|| {
    Vehicles::parse(include_str!("../../assets/vehicles.json"))
        .unwrap_or_else(|e| panic!("assets/vehicles.json: {e}"))
});

impl Vehicles {
    pub(crate) fn parse(json: &str) -> Result<Self, String> {
        let list: BTreeMap<String, Vehicle> =
            serde_json::from_str(json).map_err(|e| e.to_string())?;
        let mut roads = Vec::new();
        let list = list
            .into_iter()
            .map(|(name, mut v)| {
                check_parts(&name, &v.parts)?;
                VILLAGERS.check_arms(&name, &Arms::Hold(v.hold.clone()))?;
                if !(v.hitch > 0.
                    && v.beside > 0.
                    && !v.grips.is_empty()
                    && v.bed.most > 0
                    && v.bed.size.iter().all(|s| *s > 0.))
                {
                    return Err(format!(
                        "{name} needs a hitch, a grip, room beside it and a bed that holds something"
                    ));
                }
                if roads.contains(&v.road) {
                    return Err(format!("{name} shares its road kind with another vehicle"));
                }
                roads.push(v.road);
                (v.reach, v.length) = crate::render::measure_vehicle(&name, &v)?;
                Ok((name, v))
            })
            .collect::<Result<_, String>>()?;
        Ok(Self(list))
    }

    /// The vehicle towed on this road kind, and its template index.
    pub(crate) fn on(&self, road: Ribbon) -> Option<(usize, &Vehicle)> {
        self.0.values().enumerate().find(|(_, v)| v.road == road)
    }

    pub(crate) fn get(&self, index: usize) -> &Vehicle {
        self.0
            .values()
            .nth(index)
            .expect("a vehicle index from this kit")
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &Vehicle> {
        self.0.values()
    }
}
