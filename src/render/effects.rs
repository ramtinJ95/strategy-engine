//! Presentation effects that can be switched off to compare and cost them.
//! One table drives the Graphics panel, the typed control and the profiler.
//! To add an effect, add a variant and a row here, then make its pass or
//! its shader branch read the row's flag: `effect(EFFECT_NAME)` in WGSL,
//! where render::shaders::prelude names it after the variant.
//! Effects never touch the simulation, saves or picking.

use super::ScenePass;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Shadows,
    Materials,
    Water,
    WaterDepth,
    Bounce,
    Atmosphere,
    Sky,
    Lamps,
    Rain,
    Wind,
}

/// The work an effect saves when it is off.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Skips {
    /// These whole render passes are not encoded.
    Passes(&'static [ScenePass]),
    /// These passes skip a shader branch. Its cost shows only as a change
    /// in their time, not as a pass of its own.
    Branch(&'static [ScenePass]),
}

pub struct Row {
    pub effect: Effect,
    pub label: &'static str,
    /// The bit a shader tests with `effect(flag)`.
    pub flag: u32,
    pub skips: Skips,
}

pub const EFFECTS: [Row; 10] = [
    Row {
        effect: Effect::Shadows,
        label: "Sun shadows",
        flag: 1,
        skips: Skips::Passes(&[ScenePass::Shadow]),
    },
    Row {
        effect: Effect::Materials,
        label: "Painted materials",
        flag: 2,
        skips: Skips::Branch(&[ScenePass::Camera]),
    },
    Row {
        effect: Effect::Water,
        label: "Water surface",
        flag: 4,
        skips: Skips::Branch(&[ScenePass::Water]),
    },
    Row {
        effect: Effect::Bounce,
        label: "Bounce light",
        flag: 8,
        skips: Skips::Branch(&[ScenePass::Camera, ScenePass::Water]),
    },
    Row {
        effect: Effect::Atmosphere,
        label: "Atmosphere",
        flag: 16,
        skips: Skips::Branch(&[ScenePass::Camera, ScenePass::Water]),
    },
    Row {
        effect: Effect::Sky,
        label: "Sky visibility",
        flag: 32,
        skips: Skips::Passes(&[ScenePass::SkyStill, ScenePass::SkyMovers]),
    },
    // Off, water hides its bed at any depth, as before the water pass.
    Row {
        effect: Effect::WaterDepth,
        label: "Water depth",
        flag: 64,
        skips: Skips::Branch(&[ScenePass::Water]),
    },
    Row {
        effect: Effect::Lamps,
        label: "Lamplight",
        flag: 128,
        skips: Skips::Branch(&[ScenePass::Camera, ScenePass::Water]),
    },
    Row {
        effect: Effect::Rain,
        label: "Rain and wet ground",
        flag: 256,
        skips: Skips::Branch(&[ScenePass::Camera, ScenePass::Water]),
    },
    Row {
        effect: Effect::Wind,
        label: "Wind and smoke",
        flag: 512,
        skips: Skips::Branch(&[ScenePass::Shadow, ScenePass::Camera, ScenePass::Water]),
    },
];

impl Effect {
    /// The name in commands, which the shaders' constant takes after.
    pub(super) fn id(self) -> String {
        let id = serde_json::to_value(self).expect("a plain name");
        id.as_str().expect("a plain name").to_owned()
    }
}

fn row(effect: Effect) -> &'static Row {
    EFFECTS.iter().find(|r| r.effect == effect).unwrap()
}

/// Which effects are off. The default draws every effect.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Effects {
    off: u32,
}

impl Effects {
    pub fn on(self, effect: Effect) -> bool {
        self.off & row(effect).flag == 0
    }

    pub fn set(&mut self, effect: Effect, on: bool) {
        let flag = row(effect).flag;
        self.off = if on {
            self.off & !flag
        } else {
            self.off | flag
        };
    }

    /// The uniform word: a set bit turns that effect off.
    pub(crate) fn off_bits(self) -> u32 {
        self.off
    }

    pub fn off(self) -> impl Iterator<Item = Effect> {
        EFFECTS
            .iter()
            .map(|r| r.effect)
            .filter(move |&e| !self.on(e))
    }
}

#[test]
fn every_row_has_a_distinct_flag_and_a_shader_switch() {
    let shader = [
        super::shaders::water(super::multisample::PREFERRED),
        super::shaders::settlement(),
        super::shaders::rain(),
        super::shaders::smoke(),
    ]
    .concat();
    let mut seen = 0;
    for row in &EFFECTS {
        assert_eq!(row.flag.count_ones(), 1, "{}", row.label);
        assert_eq!(seen & row.flag, 0, "{}", row.label);
        seen |= row.flag;
        let switch = format!("effect(EFFECT_{})", row.effect.id().to_uppercase());
        assert!(shader.contains(&switch), "{} has no {switch}", row.label);
    }
}
