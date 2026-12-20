//! Fixed presentation fixture. Index 0 is ground, 1..=16 are the
//! plan's spans in key order. No terrain, trial or plan owns the mask.
use crate::{Session, World, terrain::GROUND};

// Keep the ordinary entry point intact. Even forwarding its input
// through a shared lighting helper moved two blue bytes on Metal.
pub(super) fn shader() -> String {
    let (common, lighting) = include_str!("settlement.wgsl")
        .split_once("@fragment fn shade(s: Surface) -> @location(0) vec4f {")
        .expect("settlement fragment entry");
    [
        common,
        include_str!("wear.wgsl"),
        "@fragment fn shade(face: Surface) -> @location(0) vec4f { let s = worn_surface(face);",
        lighting,
    ]
    .concat()
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Cell {
    level: String,
    xz: [i32; 2],
    grade: i32,
}

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Tile {
    origin: [i32; 2],
    level: u32,
    pad: u32,
    // Raw upload assumes little-endian words: the first grade is in bits 0..7.
    grades: [u8; 48 * 48],
}

pub(super) fn level(world: &World, name: &str) -> Option<u8> {
    std::iter::once(GROUND)
        .chain(world.spans.keys().map(String::as_str))
        .position(|id| id == name)
        .map(|i| i as u8)
}

impl Session {
    pub(crate) fn clear_wear(&mut self) {
        if self.wear.take().is_some() {
            self.reset_renderer();
        }
    }

    pub fn load_wear_fixture_file(&mut self, path: &std::path::Path) -> Result<(), String> {
        self.load_wear_fixture(&crate::scenario::read_regular(path, "wear fixture", 16384)?)
    }

    fn load_wear_fixture(&mut self, source: &str) -> Result<(), String> {
        if self.emission.is_some() {
            return Err(super::MIXED_FIXTURES.into());
        }
        let cells: Vec<Cell> = serde_json::from_str(source).map_err(|e| e.to_string())?;
        if !(1..=64).contains(&cells.len()) {
            return Err("wear fixture requires 1 to 64 cells".into());
        }
        let mut decks = [[[0f32; 2]; 2]; 16];
        for (deck, span) in decks.iter_mut().zip(self.world.spans.values()) {
            let b = span.bounds();
            *deck = [b.min, b.max].map(|p| p.as_vec2().to_array());
        }
        let mut tiles = Vec::<Tile>::new();
        let half = self
            .world
            .relief
            .as_ref()
            .map_or(10000, |f| i32::from(f.plan.side / 2));
        for cell in cells {
            let level = u32::from(level(&self.world, &cell.level).ok_or("unknown wear level")?);
            let xz = cell.xz;
            if !xz.iter().all(|n| (-half..half).contains(n)) {
                return Err("wear cell outside map".into());
            }
            if !(1..=3).contains(&cell.grade) {
                return Err("wear grade must be 1 to 3".into());
            }
            let origin = xz.map(|n| (n + half).div_euclid(48) * 48 - half);
            let tile = match tiles
                .iter()
                .position(|t| t.origin == origin && t.level == level)
            {
                Some(i) => &mut tiles[i],
                None if tiles.len() == 4 => return Err("wear fixture exceeds 4 tile layers".into()),
                None => tiles.push_mut(Tile {
                    origin,
                    level,
                    pad: 0,
                    grades: [0; 48 * 48],
                }),
            };
            let index = (xz[0] - origin[0] + 48 * (xz[1] - origin[1])) as usize;
            if tile.grades[index] != 0 {
                return Err("duplicate wear cell".into());
            }
            tile.grades[index] = cell.grade as u8;
        }
        self.wear = Some([bytemuck::bytes_of(&decks), bytemuck::cast_slice(&tiles)].concat());
        self.reset_renderer();
        Ok(())
    }
}

#[test]
fn malformed_wear_keeps_the_entire_previous_mask() {
    let mut s = Session::default();
    let ok = r#"{"level":"ground","xz":[-1,2],"grade":2}"#;
    s.load_wear_fixture(&format!("[{ok}]")).unwrap();
    let before = s.wear.clone().unwrap();
    for (tail, error) in [
        (ok.replace("ground", "missing"), "unknown wear level"),
        (ok.replace("-1", "10000"), "wear cell outside map"),
        (ok.replace(":2}", ":4}"), "wear grade must be 1 to 3"),
        ([ok; 64].join(","), "wear fixture requires 1 to 64 cells"),
        (ok.to_owned(), "duplicate wear cell"),
        (
            (1..=4)
                .map(|i| ok.replace("-1", &(i * 48).to_string()))
                .collect::<Vec<_>>()
                .join(","),
            "wear fixture exceeds 4 tile layers",
        ),
    ] {
        let bad = format!("[{},{}]", ok.replace(":2}", ":1}"), tail);
        assert_eq!(s.load_wear_fixture(&bad).unwrap_err(), error);
        assert!(s.wear.as_ref() == Some(&before));
    }
    s.execute(crate::Command::Reset {}).unwrap();
    assert!(s.wear.is_none());
}
