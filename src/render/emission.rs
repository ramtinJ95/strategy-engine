//! Resident capture comparison only. Neither the fixture nor the tagged
//! vertices belong to the saved plan, physical assembly or simulation.
use super::{buffers::Geometry, mesh::Vertex};
use crate::{
    Landmark, Part, PlacedSite, Session,
    geometry::{self, Paint},
};
use glam::Vec3;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    lantern_caps: bool,
    door_glass: bool,
    #[serde(default)]
    warm_dusk: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Lamps {
    lantern_caps: bool,
    door_glass: bool,
}

pub(crate) struct Emission {
    pub(crate) warm_dusk: bool,
    pub(super) lamps: Lamps,
    pub(super) geometry: Option<Geometry>,
}

impl Session {
    pub fn load_emission_fixture_file(&mut self, path: &std::path::Path) -> Result<(), String> {
        self.load_emission_fixture(&crate::scenario::read_regular(
            path,
            "emission fixture",
            256,
        )?)
    }

    pub(super) fn load_emission_fixture(&mut self, source: &str) -> Result<(), String> {
        if self.wear.is_some() {
            return Err(super::MIXED_FIXTURES.into());
        }
        // Serde also accepts positional arrays for structs. Require names.
        if !source.trim_start().starts_with('{') {
            return Err("emission fixture requires an object".into());
        }
        let Preview {
            lantern_caps,
            door_glass,
            warm_dusk,
        } = serde_json::from_str(source).map_err(|e| e.to_string())?;
        if !lantern_caps && !door_glass && !warm_dusk {
            return Err("emission fixture needs a cap or pane selection".into());
        }
        let lamps = Lamps {
            lantern_caps,
            door_glass,
        };
        if let Some(old) = &mut self.emission
            && old.lamps == lamps
        {
            old.warm_dusk = warm_dusk;
        } else {
            self.emission = Some(Box::new(Emission {
                warm_dusk,
                lamps,
                geometry: None,
            }));
        }
        Ok(())
    }
}

// High bit is outside the 128 atlas codes. Kind 3 is unused by the wear
// fixture.
pub(super) const EMISSIVE_PLAIN: u8 = 131;

impl Lamps {
    pub(super) fn selects(
        self,
        site: &PlacedSite,
        part: Part,
        center: Vec3,
        axes: [Vec3; 3],
        paint: Paint,
    ) -> bool {
        match part {
            Part::Roof => {
                self.lantern_caps
                    && site.landmark == Some(Landmark::Lantern)
                    && paint == geometry::LANTERN_CAP
            }
            Part::Wall if self.door_glass && site.door.is_some() && paint == geometry::GLASS => {
                let (front, jamb) = site.jamb();
                // Only panes in the entrance plane, including slits. Allow
                // for the kit's snapped origin at the 10 km map boundary.
                let local = center - geometry::ground(site.center, 0.);
                (local - jamb).dot(front).abs() < 0.01
                    && axes
                        .iter()
                        .any(|a| (a.dot(front).abs() - geometry::PANE_DEPTH * 0.5).abs() < 1e-4)
            }
            _ => false,
        }
    }

    pub(super) fn flag(
        self,
        site: &PlacedSite,
        part: Part,
        center: Vec3,
        axes: [Vec3; 3],
        paint: Paint,
        vertices: &mut [Vertex],
    ) {
        let selected = self.selects(site, part, center, axes, paint);
        if selected {
            // Blocks never share vertices with neighbours.
            for vertex in vertices {
                vertex.paint[3] = EMISSIVE_PLAIN;
            }
        }
    }
}
