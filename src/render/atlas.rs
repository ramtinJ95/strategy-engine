//! One repeating 4 m square per finish. Each pair of array slices holds
//! tint + roughness and tangent normal + cavity, including their own mips.
use crate::geometry::finish;
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;
use wgpu::{self as gpu, util::DeviceExt};

const SIDE: usize = 64;
const LEVELS: u32 = SIDE.ilog2() + 1;
const SOURCE: &str = include_str!("../../assets/finishes.json");
static FINISHES: LazyLock<Result<Vec<Finish>, String>> =
    LazyLock::new(|| parse(SOURCE).map_err(|e| format!("assets/finishes.json: {e}")));

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct AtlasStats {
    pub width: u32,
    pub height: u32,
    pub layers: u32,
    pub mip_count: u32,
    pub format: &'static str,
    pub estimated_resident_bytes: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Finish {
    code: u8,
    name: String,
    layers: Vec<Layer>,
    // Plain pigment, grass and scree bypass the atlas.
    palette: Option<Palette>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Palette {
    shade: [u8; 3],
    light: [u8; 3],
    relief: f32,
    roughness: u8,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Layer {
    Wash,
    Plaster,
    Grit,
    Tile,
    Courses,
    Grain,
    Staves,
    Boards,
    Ripples,
    Leaves,
    Lichen,
}

fn parse(source: &str) -> Result<Vec<Finish>, String> {
    let finishes: Vec<Finish> = serde_json::from_str(source).map_err(|e| e.to_string())?;
    // Two slices per code, within the WebGPU minimum 256 array layers.
    if !(finish::BUILTINS.len()..=128).contains(&finishes.len()) {
        return Err("expected all built-in finishes and at most 128 codes".into());
    }
    for (i, f) in finishes.iter().enumerate() {
        if i != usize::from(f.code) {
            return Err(format!(
                "expected unique consecutive codes: wanted {i}, got {}",
                f.code
            ));
        }
        if f.name.is_empty()
            || f.name.trim() != f.name
            || finishes[..i].iter().any(|a| a.name == f.name)
        {
            return Err(format!(
                "empty, untrimmed or duplicate finish name at code {i}: {:?}",
                f.name
            ));
        }
        if matches!(f.code, finish::PLAIN | finish::GRASS | finish::SCREE) {
            if f.palette.is_some() || !f.layers.is_empty() {
                return Err(format!(
                    "{}: untextured finish cannot have layers or palette",
                    f.name
                ));
            }
            continue;
        }
        if !(1..=16).contains(&f.layers.len()) {
            return Err(format!("{}: expected 1..16 layers", f.name));
        }
        let p = f
            .palette
            .as_ref()
            .ok_or_else(|| format!("{}: missing palette", f.name))?;
        if !(0.0..=1.0).contains(&p.relief) {
            return Err(format!("{}: relief must be in 0..1", f.name));
        }
    }
    for (&(code, name), f) in finish::BUILTINS.iter().zip(&finishes) {
        if f.code != code || f.name != name {
            return Err(format!(
                "built-in finish {code} must be {name}, got {}",
                f.name
            ));
        }
    }
    Ok(finishes)
}

// Mesh paints are internal, not user input. An invalid code would otherwise
// silently sample the last array slice for both colour and normal.
pub(super) fn check_code(code: u8) {
    let index = usize::from(code);
    assert!(
        code == finish::GLOW
            || index < finish::BUILTINS.len()
            || FINISHES.as_ref().is_ok_and(|f| index < f.len()),
        "invalid mesh finish byte {code}"
    );
}

/// Resolve the fourth Paint byte without creating a graphics device.
pub fn finish_code(name: &str) -> Result<u8, String> {
    FINISHES
        .as_ref()
        .map_err(Clone::clone)?
        .iter()
        .find(|f| f.name == name)
        .map(|f| f.code)
        .ok_or_else(|| format!("unknown finish {name:?}"))
}

// Small, overlapping strokes. Integer coordinates wrap even for staggered
// rows and diagonal strokes that begin outside the cell.
fn noise(x: usize, y: usize) -> i32 {
    let mut h = (x + SIDE * y) as u32;
    h = (h ^ 0xa53c9e51).wrapping_mul(0x9e3779b9);
    h = (h ^ (h >> 16)).wrapping_mul(0x85ebca6b);
    (h >> 29) as i32
}

fn dab(x: usize, y: usize, width: usize, height: usize) -> i32 {
    let x = x % SIDE / width;
    let y = y % SIDE / height;
    // Subtract a wrapped translation of the same field: exactly zero
    // mean over the cell, even for the coarsest strokes.
    noise(x, y) - noise((x + 3) % (SIDE / width), (y + 5) % (SIDE / height))
}

fn leaf_mass(x: usize, y: usize, size: usize) -> i32 {
    let blend = |a, b, t: usize| a * (size - t) as i32 + b * t as i32;
    let row = |y| {
        blend(
            dab(x, y, size, size),
            dab(x + size, y, size, size),
            x % size,
        )
    };
    let sum = blend(row(y), row(y + size), y % size);
    (2 * sum) / (size * size) as i32
}

impl Layer {
    fn tone(self, x: usize, y: usize) -> i32 {
        match self {
            Self::Wash => dab(x + y, y, 16, 8) / 2 + dab(x + 3, y + 3, 8, 8) / 2,
            Self::Plaster => dab(x + y, y, 4, 2) / 3 + dab(x, y, 2, 1) / 4,
            Self::Grit => dab(x, y, 4, 4) / 2 + dab(x, y, 1, 1) / 2,
            Self::Tile => {
                let x = x + (y / 8 % 2) * 2;
                let glaze = dab(x, y, 4, 8) * 3 / 2 + dab(x + y, y, 2, 2) / 3;
                glaze
                    + match (x % 4, y % 8) {
                        (_, 0) => -20,
                        (0, _) => -8,
                        (1, 1..=3) => 9,
                        (_, 1) => 8,
                        (_, 7) => -3,
                        _ => 3,
                    }
            }
            Self::Courses => {
                let x = x + (y / 4 % 2) * 4;
                dab(x, y, 8, 4)
                    + match (x % 8, y % 4) {
                        (0, _) | (_, 0) => -13,
                        (1, _) | (_, 3) => 8,
                        _ => 1,
                    }
            }
            Self::Grain => dab(x, y, 1, 8) + dab(x + 1, y + 3, 2, 16) / 2,
            Self::Staves => dab(x, 0, 4, SIDE) + [-19, 9, 3, 2][x % 4],
            Self::Boards => {
                let y = y + (x / 4 % 2) * 16;
                dab(x, y, 4, 32)
                    + if y.is_multiple_of(32) {
                        -18
                    } else {
                        [-17, 7, 3, 2][x % 4]
                    }
            }
            Self::Ripples => (dab(x, y, 8, 1) * 3 + dab(x + 4, y, 8, 2)).max(-8),
            Self::Leaves => leaf_mass(x, y, 8) + leaf_mass(x + y, y, 4) + dab(x + y, y, 4, 2) / 2,
            Self::Lichen => dab(x, y, 8, 8) * 2 + dab(x + y, y, 4, 2),
        }
    }
}

impl Palette {
    // A finite 65-swatch ramp in sRGB tint space. 128 leaves a pigment
    // unchanged. Filter tone indices, not channels, to stay on the ramp.
    fn tint(&self, tone: i32) -> [u8; 3] {
        let end = if tone < 0 { self.shade } else { self.light };
        end.map(|c| (128 + (i32::from(c) - 128) * tone.abs() / 32) as u8)
    }
}

fn bake(finishes: &[Finish]) -> Vec<u8> {
    let mut data = Vec::new();
    for finish in finishes {
        let base: Vec<_> = (0..SIDE * SIDE)
            .map(|i| {
                finish
                    .layers
                    .iter()
                    .map(|l| l.tone(i % SIDE, i / SIDE))
                    .sum::<i32>()
                    .clamp(-32, 32)
            })
            .collect();
        let mut normals: Vec<u8> = Vec::new();
        for level in 0..LEVELS {
            let stride = 1 << level;
            let side = SIDE / stride;
            // Each footprint averages the original cell, rounding just once.
            let mut tones = vec![0i32; side * side];
            let mut cavities = vec![0u32; side * side];
            for (i, &t) in base.iter().enumerate() {
                let dst = i / SIDE / stride * side + i % SIDE / stride;
                tones[dst] += t;
                if level > 0 {
                    cavities[dst] += u32::from(normals[i * 4 + 3]);
                }
            }
            let tone = |x: usize, y: usize| {
                (tones[y % side * side + x % side] as f32 / (stride * stride) as f32).round() as i32
            };
            for y in 0..side {
                for x in 0..side {
                    let Some(p) = &finish.palette else {
                        data.extend([128; 4]);
                        normals.extend([128u8, 128, 255, 255]);
                        continue;
                    };
                    let t = tone(x, y);
                    let roughness = p.roughness.saturating_add_signed((-2 * t) as i8);
                    data.extend(p.tint(t));
                    data.push(roughness);
                    // Rebuild relief from this level's wrapped height field.
                    // A coarse texel spans more metres, so slopes flatten.
                    let l = tone(x + side - 1, y);
                    let r = tone(x + 1, y);
                    let b = tone(x, y + side - 1);
                    let a = tone(x, y + 1);
                    let scale = p.relief / (32 * stride) as f32;
                    let n =
                        Vec3::new((l - r) as f32 * scale, (b - a) as f32 * scale, 1.).normalize();
                    // Occlusion survives even when the average normal
                    // goes flat. Filter the stored base alpha, not slopes.
                    let cavity = if level == 0 {
                        let depth = (l + r + b + a - 4 * t).max(0) as f32 * scale;
                        (255. - 38. * depth).clamp(0., 255.)
                    } else {
                        cavities[y * side + x] as f32 / (stride * stride) as f32
                    };
                    normals.extend(n.to_array().map(|c| (128. + 127. * c).round() as u8));
                    normals.push(cavity.round() as u8);
                }
            }
        }
        data.extend(normals);
    }
    data
}

pub(super) fn upload(
    device: &gpu::Device,
    queue: &gpu::Queue,
) -> Result<(gpu::TextureView, AtlasStats), String> {
    let finishes = FINISHES.as_ref().map_err(Clone::clone)?;
    let data = bake(finishes);
    let stats = AtlasStats {
        width: SIDE as u32,
        height: SIDE as u32,
        layers: 2 * finishes.len() as u32,
        mip_count: LEVELS,
        format: "Rgba8Unorm",
        estimated_resident_bytes: data.len() as u64,
    };
    let texture = device.create_texture_with_data(
        queue,
        &gpu::TextureDescriptor {
            label: Some("painted finishes"),
            size: gpu::Extent3d {
                width: stats.width,
                height: stats.height,
                depth_or_array_layers: stats.layers,
            },
            mip_level_count: LEVELS,
            sample_count: 1,
            dimension: gpu::TextureDimension::D2,
            format: gpu::TextureFormat::Rgba8Unorm,
            usage: gpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        gpu::util::TextureDataOrder::LayerMajor,
        &data,
    );
    Ok((texture.create_view(&Default::default()), stats))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finish_codes_are_stable_and_invalid_definitions_fail() {
        assert_eq!(size_of::<super::super::Vertex>(), 16);
        for (i, &(code, name)) in finish::BUILTINS.iter().enumerate() {
            assert_eq!(code, i as u8);
            assert_eq!(finish_code(name).unwrap(), i as u8);
        }
        // All module-scope constants in the shader are built-in finish bytes,
        // but for the sizes of the grid of lamps.
        // Check the declarations, not a second list of shader special cases.
        let shader = gpu::naga::front::wgsl::parse_str(include_str!("settlement.wgsl")).unwrap();
        for (_, constant) in shader.constants.iter() {
            let name = constant.name.as_deref().unwrap();
            let gpu::naga::Expression::Literal(gpu::naga::Literal::U32(code)) =
                shader.global_expressions[constant.init]
            else {
                panic!("{name} must be a finish byte");
            };
            if let Some(size) = match name {
                "LAMP_GRID" => Some(crate::render::lamps::GRID),
                "LAMP_CELL" => Some(crate::render::lamps::CELL),
                _ => None,
            } {
                assert_eq!(code as usize, size, "{name}");
                continue;
            }
            let &(expected, builtin) = finish::BUILTINS
                .get(code as usize)
                .unwrap_or_else(|| panic!("unknown shader finish {name} = {code}"));
            assert_eq!(code, u32::from(expected));
            assert_eq!(name, builtin.to_uppercase());
        }
        assert!(finish_code("unknown").is_err());
        for (field, value, message) in [
            ("code", serde_json::json!(4), "consecutive"),
            ("name", serde_json::json!("oak"), "duplicate"),
            ("name", serde_json::json!("renamed"), "built-in"),
            ("layers", serde_json::json!([]), "layers"),
            ("layers", serde_json::json!(["typo"]), "typo"),
            ("palette", serde_json::json!(null), "missing palette"),
            ("colour", serde_json::json!(1), "unknown field"),
        ] {
            let mut bad: serde_json::Value = serde_json::from_str(SOURCE).unwrap();
            bad[3][field] = value;
            assert!(parse(&bad.to_string()).err().unwrap().contains(message));
        }
        let mut bad: serde_json::Value = serde_json::from_str(SOURCE).unwrap();
        bad[3]["palette"]["relief"] = serde_json::json!(-1);
        assert!(parse(&bad.to_string()).err().unwrap().contains("relief"));
        let mut reordered: serde_json::Value = serde_json::from_str(SOURCE).unwrap();
        reordered.as_array_mut().unwrap().swap(3, 4);
        assert!(parse(&reordered.to_string()).is_err());
    }

    #[test]
    fn wrapped_dabs_have_no_bias() {
        for width in (0..=4).map(|p| 1 << p) {
            for height in (0..=6).map(|p| 1 << p) {
                let total: i32 = (0..SIDE * SIDE)
                    .map(|i| dab(i % SIDE, i / SIDE, width, height))
                    .sum();
                assert_eq!(total, 0);
            }
        }
    }

    #[test]
    fn every_mip_is_cell_local_and_palette_preserving() {
        let finishes = parse(SOURCE).unwrap();
        let data = bake(&finishes);
        assert!(data == bake(&parse(SOURCE).unwrap()));
        let bytes = 4 * (0..LEVELS).map(|i| (SIDE >> i).pow(2)).sum::<usize>();
        assert_eq!(data.len(), finishes.len() * bytes * 2);
        for (finish, cell) in finishes.iter().zip(data.chunks_exact(2 * bytes)) {
            // Removing every other finish must leave both entire slices unchanged.
            assert!(cell == bake(std::slice::from_ref(finish)));
            let (tint, relief) = cell.split_at(bytes);
            let normals = relief.as_chunks::<4>().0;
            for n in normals {
                let normal = (Vec3::new(n[0] as f32, n[1] as f32, n[2] as f32) - 128.) / 127.;
                assert!((normal.length() - 1.).abs() < 0.007 && normal.z > 0.);
            }
            let Some(p) = &finish.palette else {
                assert!(tint.iter().all(|c| *c == 128));
                continue;
            };
            let colors = tint.as_chunks::<4>().0;
            assert!(colors.iter().any(|c| c[3] != tint[3]));
            assert!(normals.iter().any(|n| n[3] < 255 && n[..2] != [128, 128]));
            let swatches: Vec<_> = (-32..=32).map(|tone| p.tint(tone)).collect();
            assert!(colors.iter().all(|c| swatches.iter().any(|s| *s == c[..3])));
            assert_eq!(&relief[bytes - 4..bytes - 1], [128, 128, 255]);
            check_footprints(normals, 3);
        }
    }

    #[test]
    fn linear_tint_filters_the_stored_base() {
        // A linear palette makes red a direct measure of tone, with
        // neither channel rounding nor a kink at the middle swatch.
        let mut tile = parse(SOURCE).unwrap().remove(usize::from(finish::TILE));
        let p = tile.palette.as_mut().unwrap();
        p.shade[0] = 96;
        p.light[0] = 160;
        let data = bake(&[tile]);
        let colors = data[..data.len() / 2].as_chunks::<4>().0;
        assert!(colors.iter().any(|c| c[0] < 128));
        assert!(colors.iter().any(|c| c[0] > 128));
        check_footprints(colors, 0);
    }

    fn check_footprints(pixels: &[[u8; 4]], channel: usize) {
        let (base, mips) = pixels.split_at(SIDE * SIDE);
        let mut out = mips.iter();
        for level in 1..LEVELS {
            let step = 1 << level;
            for rows in base.chunks_exact(SIDE * step) {
                for x in (0..SIDE).step_by(step) {
                    let sum: usize = rows
                        .as_chunks::<SIDE>()
                        .0
                        .iter()
                        .flat_map(|row| &row[x..x + step])
                        .map(|p| usize::from(p[channel]))
                        .sum();
                    let actual = usize::from(out.next().unwrap()[channel]);
                    assert!(sum.abs_diff(actual * step * step) <= step * step / 2);
                }
            }
        }
        assert!(out.next().is_none());
    }
}
