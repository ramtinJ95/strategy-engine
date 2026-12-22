//! Painted local inputs: one coarse grid of percent multipliers per input,
//! laid over a 384 m map in 16 m cells. 100% leaves an input as derived.
use super::{Hydrology, WaterInput};
use crate::terrain::relief::smooth;
use glam::DVec2;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::sync::{LazyLock, Mutex};

/// The one map side the grid fits. Paint elsewhere is refused, never stretched.
pub const SIDE: u16 = 384;
const CELL: f64 = 16.;
const N: usize = SIDE as usize / CELL as usize;

/// A land input a brush can scale.
pub struct Input {
    pub id: &'static str,
    pub label: &'static str,
    /// Lowest and highest multiplier, in percent.
    pub range: [u8; 2],
    /// Share of a stroke's radius painted at full strength before it fades.
    pub core: f64,
    /// Why painting this input cannot change a plan's water, if it cannot.
    pub inert: fn(&Hydrology) -> Option<&'static str>,
}

pub const INPUTS: [Input; 2] = [
    // The plan's mm/day, before soil soaks any of it.
    Input {
        id: "rain",
        label: "Rain",
        range: [0, 250],
        core: 0.5,
        inert: |_| None,
    },
    // What the drainage graph says the soil soaks.
    Input {
        id: "soak",
        label: "Soil soak",
        range: [0, 250],
        core: 0.3,
        inert: |plan| {
            matches!(plan.water, WaterInput::Runoff(_))
                .then_some("direct runoff soaks nothing; choose rainfall to paint soil soak")
        },
    },
];
pub(super) const RAIN: usize = 0;
pub(super) const SOAK: usize = 1;

type Grid = [[u8; N * N]; INPUTS.len()];
static BLANK: Grid = [[100; N * N]; INPUTS.len()];

/// The painted grids, each kept once for the life of the process so a plan
/// stays small and Copy. Only distinct grids a stroke or file produced are
/// kept, about 1 KiB each.
static GRIDS: LazyLock<Mutex<HashSet<&'static Grid>>> = LazyLock::new(Default::default);

/// Every paintable input's multipliers; None is all 100%.
#[derive(Clone, Copy, Default)]
pub struct Paint(Option<&'static Grid>);

impl PartialEq for Paint {
    fn eq(&self, other: &Self) -> bool {
        self.grid() == other.grid()
    }
}

impl std::fmt::Debug for Paint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Paint").field(&self.write()).finish()
    }
}

/// On the wire: each painted input's cells that are not 100%, as
/// [column, row, percent] from the map's northwest corner.
pub(super) type Wire = BTreeMap<String, Vec<[u16; 3]>>;

fn input(id: &str) -> Result<usize, String> {
    INPUTS.iter().position(|i| i.id == id).ok_or_else(|| {
        let ids: Vec<_> = INPUTS.iter().map(|i| i.id).collect();
        format!("unknown paint input {id}; one of {}", ids.join(", "))
    })
}

impl Paint {
    fn new(grid: Grid) -> Self {
        if grid == BLANK {
            return Self(None);
        }
        let mut grids = GRIDS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&kept) = grids.get(&grid) {
            return Self(Some(kept));
        }
        let kept: &'static Grid = Box::leak(Box::new(grid));
        grids.insert(kept);
        Self(Some(kept))
    }

    fn grid(&self) -> &'static Grid {
        self.0.unwrap_or(&BLANK)
    }

    pub fn is_blank(&self) -> bool {
        self.0.is_none()
    }

    pub(crate) fn layers(&self) -> &'static [[u8; N * N]] {
        self.grid()
    }

    /// The multiplier, in percent, on input `k` at a point of the map.
    pub(crate) fn percent(&self, k: usize, p: DVec2) -> u64 {
        let [c, r] = ((p + f64::from(SIDE / 2)) / CELL)
            .floor()
            .to_array()
            .map(|v| (v.max(0.) as usize).min(N - 1));
        self.grid()[k][r * N + c].into()
    }

    pub(super) fn read(wire: Wire) -> Result<Self, String> {
        let mut grid = BLANK;
        for (id, cells) in wire {
            let k = input(&id)?;
            let [lo, hi] = INPUTS[k].range.map(u16::from);
            for [c, r, pct] in cells {
                if c as usize >= N || r as usize >= N || !(lo..=hi).contains(&pct) {
                    return Err(format!(
                        "paint cell {c},{r} at {pct}% is outside the {id} grid or range"
                    ));
                }
                grid[k][r as usize * N + c as usize] = pct as u8;
            }
        }
        Ok(Self::new(grid))
    }

    pub(super) fn write(&self) -> Wire {
        let cells = |layer: &[u8; N * N]| -> Vec<[u16; 3]> {
            (0..N * N)
                .filter(|&i| layer[i] != 100)
                .map(|i| [(i % N) as u16, (i / N) as u16, layer[i].into()])
                .collect()
        };
        INPUTS
            .iter()
            .zip(self.grid())
            .map(|(input, layer)| (input.id.to_owned(), cells(layer)))
            .filter(|(_, cells)| !cells.is_empty())
            .collect()
    }
}

/// One brush stroke on a painted input.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Stroke {
    /// A paintable input: "rain" or "soak".
    pub input: String,
    /// Centre, world metres.
    pub at: [f64; 2],
    #[schemars(range(min = 1, max = 192))]
    pub radius: f64,
    /// Percent points added at full strength; negative lowers.
    pub strength: i16,
    /// Return cells under the brush to 100% instead.
    #[serde(default)]
    pub erase: bool,
}

impl Stroke {
    /// Paint the plan on a map `side` metres across. A stroke that changes
    /// no cell is refused.
    pub fn apply(&self, plan: &mut Hydrology, side: u16) -> Result<(), String> {
        plan.paint = Paint::new(self.grid(plan, side)?);
        Ok(())
    }

    /// Whether `apply` would succeed, without keeping the grid it makes.
    pub fn check(&self, plan: &Hydrology, side: u16) -> Result<(), String> {
        self.grid(plan, side).map(drop)
    }

    /// The ground a stroke covers: its centre, the radius painted at full
    /// strength and the radius where it fades out. Erasing resets every
    /// covered cell, so its full-strength radius is the whole brush. None for
    /// an unknown input.
    pub fn footprint(&self) -> Option<(DVec2, f64, f64)> {
        let core = INPUTS[input(&self.input).ok()?].core;
        let core = if self.erase { 1. } else { core };
        Some((DVec2::from(self.at), self.radius * core, self.radius))
    }

    /// A stroke on an input the plan cannot feel is refused; erasing it
    /// stays allowed, so stale paint can still be cleared.
    fn grid(&self, plan: &Hydrology, side: u16) -> Result<Grid, String> {
        let paint = plan.paint;
        if side != SIDE {
            return Err(format!("paint needs a {SIDE} m map; this one is {side} m"));
        }
        if !(1.0..=192.).contains(&self.radius) || !self.at.iter().all(|c| c.is_finite()) {
            return Err("a stroke needs a finite centre and a 1..192 m radius".into());
        }
        let k = input(&self.input)?;
        let Input {
            range, core, inert, ..
        } = INPUTS[k];
        if let Some(reason) = inert(plan).filter(|_| !self.erase) {
            return Err(reason.into());
        }
        let at = DVec2::from(self.at);
        let mut grid = *paint.grid();
        for (i, cell) in grid[k].iter_mut().enumerate() {
            let centre =
                (DVec2::new((i % N) as f64, (i / N) as f64) + 0.5) * CELL - f64::from(SIDE / 2);
            let d = centre.distance(at) / self.radius;
            if d >= 1. {
                continue;
            }
            if self.erase {
                *cell = 100;
                continue;
            }
            let w = if d <= core {
                1.
            } else {
                smooth((1. - d) / (1. - core))
            };
            let next = f64::from(*cell) + f64::from(self.strength) * w;
            *cell = next.round().clamp(range[0].into(), range[1].into()) as u8;
        }
        if grid == *paint.grid() {
            return Err("the stroke changes no paint".into());
        }
        Ok(grid)
    }
}
