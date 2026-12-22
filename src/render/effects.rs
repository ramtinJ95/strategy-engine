//! Presentation effects that can be switched off to compare and cost them.
//! One table drives the Graphics panel, the typed control and the profiler.
//! To add an effect, add a variant and a row here, then make its pass or
//! its shader branch read the row's flag (`effect(flag)` in settlement.wgsl).
//! Effects never touch the simulation, saves or picking.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Shadows,
    Materials,
    Water,
    Bounce,
    Atmosphere,
}

/// The work an effect saves when it is off.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Skips {
    /// A whole render pass is not encoded.
    Pass(&'static str),
    /// These passes skip a shader branch. Its cost shows only as a change
    /// in their time, not as a pass of its own.
    Branch(&'static [&'static str]),
}

pub struct Row {
    pub effect: Effect,
    pub label: &'static str,
    /// The bit settlement.wgsl tests with `effect(flag)`.
    pub flag: u32,
    pub skips: Skips,
}

pub const EFFECTS: [Row; 5] = [
    Row {
        effect: Effect::Shadows,
        label: "Sun shadows",
        flag: 1,
        skips: Skips::Pass("shadow"),
    },
    Row {
        effect: Effect::Materials,
        label: "Painted materials",
        flag: 2,
        skips: Skips::Branch(&["camera"]),
    },
    Row {
        effect: Effect::Water,
        label: "Water surface",
        flag: 4,
        skips: Skips::Branch(&["water"]),
    },
    Row {
        effect: Effect::Bounce,
        label: "Bounce light",
        flag: 8,
        skips: Skips::Branch(&["camera", "water"]),
    },
    Row {
        effect: Effect::Atmosphere,
        label: "Atmosphere",
        flag: 16,
        skips: Skips::Branch(&["camera", "water"]),
    },
];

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
    let shader = include_str!("settlement.wgsl");
    let renderer = include_str!("mod.rs");
    let mut seen = 0;
    for row in &EFFECTS {
        assert_eq!(row.flag.count_ones(), 1, "{}", row.label);
        assert_eq!(seen & row.flag, 0, "{}", row.label);
        seen |= row.flag;
        let switch = format!("effect({}u)", row.flag);
        assert!(shader.contains(&switch), "{} has no {switch}", row.label);
        // Every pass a row names is one the renderer encodes and times.
        let passes = match &row.skips {
            Skips::Pass(pass) => std::slice::from_ref(pass),
            Skips::Branch(passes) => passes,
        };
        for pass in passes {
            assert!(
                renderer.contains(&format!("\"{pass}\"")),
                "{}: {pass}",
                row.label
            );
        }
    }
}
