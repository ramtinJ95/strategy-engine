//! The WGSL sources, and every number they share with Rust. Each module is
//! the generated `prelude`, then common.wgsl, then the files its pipelines
//! draw with, so no number is written twice and no source is cut apart.

use super::{
    MOTION_PERIOD, SKY_FADED_TEXEL, atlas, effects::EFFECTS, lamps, mesh, multisample, rain, smoke,
};
use crate::{
    environment,
    geometry::{finish, nature},
};
use std::fmt::Write;
use wgpu as gpu;

const COMMON: &str = include_str!("common.wgsl");
const SURFACE: &str = include_str!("surface.wgsl");

/// Group 0 of every pipeline. Each layout holds only what its entry points
/// read, so each bind group lists only those (`Input::reads`).
pub(super) mod binding {
    pub const SCENE: u32 = 0;
    pub const SHADOW_MAP: u32 = 1;
    pub const SHADOW_SAMPLER: u32 = 2;
    pub const ATLAS: u32 = 3;
    pub const BRUSH: u32 = 4;
    pub const DIRECTIONS: u32 = 5;
    pub const SKY_MAP: u32 = 6;
    pub const SKY: u32 = 7;
    pub const LAMPS: u32 = 8;
    pub const SKY_STILL: u32 = 9;
    pub const RAIN_MAP: u32 = 10;
    pub const SMOKING: u32 = 11;

    pub(super) const NAMED: [(&str, u32); 12] = [
        ("SCENE", SCENE),
        ("SHADOW_MAP", SHADOW_MAP),
        ("SHADOW_SAMPLER", SHADOW_SAMPLER),
        ("ATLAS", ATLAS),
        ("BRUSH", BRUSH),
        ("DIRECTIONS", DIRECTIONS),
        ("SKY_MAP", SKY_MAP),
        ("SKY", SKY),
        ("LAMPS", LAMPS),
        ("SKY_STILL", SKY_STILL),
        ("RAIN_MAP", RAIN_MAP),
        ("SMOKING", SMOKING),
    ];
}

/// The constants every module starts with.
pub(super) fn prelude() -> String {
    let mut out = String::new();
    let mut float = |name: &str, value: f32| writeln!(out, "const {name} = {value:?};").unwrap();
    float("MOTION_PERIOD", MOTION_PERIOD as f32);
    float("RAIN_FALL", environment::RAIN_FALL);
    float("RAIN_MIN_SQUARE", rain::MIN_SQUARE);
    float("WIND_FULL", environment::Wind::FULL);
    float("SKY_FADED_TEXEL", SKY_FADED_TEXEL);
    float("LAMP_BEHIND", lamps::BEHIND);
    float("CURRENT_STEP", finish::CURRENT_STEP);
    float("ATLAS_SIDE", atlas::SIDE as f32);
    float("BANK_GREEN", f32::from(mesh::BANK_GREEN));
    float("BANK_WET_SPAN", mesh::BANK_WET_SPAN);
    let mut whole = |name: &str, value: u32| writeln!(out, "const {name} = {value}u;").unwrap();
    for row in &EFFECTS {
        whole(
            &format!("EFFECT_{}", row.effect.id().to_uppercase()),
            row.flag,
        );
    }
    whole("DIRECTIONS_PAIRS", (nature::DIRECTIONS.len() / 2) as u32);
    whole("LAMP_GRID", lamps::GRID as u32);
    whole("LAMP_CELL", lamps::CELL as u32);
    whole("LAMP_MOST", lamps::MOST as u32);
    whole("LAMP_WALLS", lamps::WALLS as u32);
    whole("LAMP_NONE", lamps::NONE.into());
    whole("LAMP_OFF_GRID", u32::MAX);
    whole("PUFFS", smoke::PUFFS);
    whole("PLACED_SLOT", mesh::PLACED_SLOT.into());
    whole("WALL_SLOT", mesh::WALL_SLOT.into());
    whole("TUNIC_TAG", mesh::TUNIC_TAG.into());
    whole("CAP_TAG", mesh::CAP_TAG.into());
    whole("MOVING_FLAG", mesh::MOVING_FLAG);
    whole("GLOW", finish::GLOW.into());
    for &(code, name) in finish::BUILTINS {
        whole(&name.to_uppercase(), code.into());
    }
    for (name, value) in binding::NAMED {
        whole(&format!("BIND_{name}"), value);
    }
    out
}

/// Every solid surface, in every pass.
pub(super) fn settlement() -> String {
    [
        &prelude(),
        "const IS_WATER = false;\n",
        COMMON,
        SURFACE,
        include_str!("settlement.wgsl"),
    ]
    .concat()
}

pub(super) fn settlement_module() -> gpu::ShaderModuleDescriptor<'static> {
    gpu::ShaderModuleDescriptor {
        label: Some("settlement"),
        source: gpu::ShaderSource::Wgsl(settlement().into()),
    }
}

/// Water, lit as every surface, over the bed the target's samples hold.
pub(super) fn water(samples: u32) -> String {
    let offsets: Vec<_> = multisample::positions(samples)
        .iter()
        .map(|[x, y]| format!("vec2f({x}., {y}.) / 16."))
        .collect();
    [
        &prelude(),
        "const IS_WATER = true;\n",
        COMMON,
        SURFACE,
        &format!("const WATER_EXTINCTION = {:?};\n", super::water::EXTINCTION),
        &format!("const SAMPLES = {samples};\n"),
        &format!("const SAMPLE_OFFSETS = array({});\n", offsets.join(", ")),
        include_str!("water.wgsl"),
    ]
    .concat()
}

pub(super) fn rain() -> String {
    [&prelude(), COMMON, include_str!("rain.wgsl")].concat()
}

pub(super) fn smoke() -> String {
    [&prelude(), COMMON, include_str!("smoke.wgsl")].concat()
}

pub(super) fn module(device: &gpu::Device, label: &str, source: String) -> gpu::ShaderModule {
    device.create_shader_module(gpu::ShaderModuleDescriptor {
        label: Some(label),
        source: gpu::ShaderSource::Wgsl(source.into()),
    })
}

#[test]
fn validate_shader_without_an_adapter() {
    use gpu::naga::{
        front::wgsl,
        valid::{Capabilities, ValidationFlags, Validator},
    };
    for source in [
        settlement(),
        rain(),
        smoke(),
        water(4),
        water(multisample::PREFERRED),
    ] {
        let module =
            wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        Validator::new(ValidationFlags::all(), Capabilities::empty())
            .validate(&module)
            .unwrap();
    }
}
