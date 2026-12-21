//! A hand cart is parts in metres: the origin is the middle of the axle
//! on the ground, +Z points along the shafts to the puller.
use super::villagers::{Arms, Part, VILLAGERS, check_parts};
use super::{Deserialize, LazyLock};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CartKit {
    /// Road distance from the axle forward to the puller.
    pub hitch: f64,
    /// The villager hold that grips the shafts.
    pub hold: String,
    pub parts: Vec<Part>,
    pub bed: Bed,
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

pub(crate) static CART: LazyLock<CartKit> = LazyLock::new(|| {
    CartKit::parse(include_str!("../../assets/cart.json"))
        .unwrap_or_else(|e| panic!("assets/cart.json: {e}"))
});

impl CartKit {
    pub(crate) fn parse(json: &str) -> Result<Self, String> {
        let kit: Self = serde_json::from_str(json).map_err(|e| e.to_string())?;
        check_parts("cart", &kit.parts)?;
        VILLAGERS.check_arms("cart", &Arms::Hold(kit.hold.clone()))?;
        if !(kit.hitch > 0. && kit.bed.most > 0 && kit.bed.size.iter().all(|s| *s > 0.)) {
            return Err("a cart needs a hitch and a bed that holds something".into());
        }
        Ok(kit)
    }
}
