//! Authored support is independent of incidental contact. Each fixture
//! slot emits one rigid section, identified by (site, slot), not its range.
use super::{Model, TIMBER};
use crate::{Part, PlacedSite, Reply, Session, Site, World};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const MAX_GROUPS: usize = 32;
const FAN: usize = 4;
// Per block: five 64-byte IDs, six numbers at 32 bytes each, and 512
// bytes for keys, punctuation and whitespace. Total: 32 × 1 KiB.
const MAX_BYTES: usize = MAX_GROUPS * ((1 + FAN) * crate::MAX_ID_LEN + 6 * 32 + 512);

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SupportGroup {
    pub id: String,
    pub root: bool,
    pub parents: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    group: SupportGroup,
    center: [f32; 3],
    size: [f32; 3],
}

impl Model {
    fn rig(blocks: Vec<Member>) -> Result<Self, String> {
        if blocks.len() > MAX_GROUPS {
            return Err(format!("at most {MAX_GROUPS} support groups"));
        }
        let mut pending = BTreeMap::new();
        let mut children = BTreeMap::<_, Vec<_>>::new();
        let mut ready = BTreeSet::new();
        for mut block in blocks {
            let g = &mut block.group;
            crate::validate_id(&g.id)?;
            if pending.contains_key(&g.id) {
                return Err("duplicate support id".into());
            }
            if g.parents.len() > FAN {
                return Err(format!("support fan-in exceeds {FAN}"));
            }
            g.parents.sort();
            if g.parents.windows(2).any(|p| p[0] == p[1]) {
                return Err("duplicate support edge".into());
            }
            if g.parents.is_empty() {
                ready.insert(g.id.clone());
            }
            for parent in &g.parents {
                if parent == &g.id {
                    return Err("support self-edge".into());
                }
                let out = children.entry(parent.clone()).or_default();
                out.push(g.id.clone());
                if out.len() > FAN {
                    return Err(format!("support fan-out exceeds {FAN}"));
                }
            }
            pending.insert(g.id.clone(), block);
        }
        if children.keys().any(|id| !pending.contains_key(id)) {
            return Err("dangling support edge".into());
        }
        if !pending.values().any(|b| b.group.root) {
            return Err("support graph needs a root".into());
        }
        if ready.iter().any(|id| !pending[id].group.root) {
            return Err("unrooted group without parents".into());
        }

        // Kahn's algorithm: take the smallest available slot, never file order.
        let mut model = Model::default();
        let mut groups = Vec::new();
        while let Some(id) = ready.pop_first() {
            let block = pending.remove(&id).unwrap();
            let (c, size) = (Vec3::from(block.center), Vec3::from(block.size));
            if size.min_element() < 0.1
                || (c.abs() + size * 0.5).max_element() > 8.
                || c.y < size.y * 0.5
            {
                return Err("support fixture block outside test rig or too small".into());
            }
            model.section(Part::Wall, |m| m.block(c, size, TIMBER));
            groups.push(block.group);
            for child in children.remove(&id).unwrap_or_default() {
                let parents = &pending[&child].group.parents;
                if parents.iter().all(|p| !pending.contains_key(p)) {
                    ready.insert(child);
                }
            }
        }
        if !pending.is_empty() {
            return Err("support cycle".into());
        }
        model.groups = groups.into();
        model.bounds = Model::extent(model.pieces.iter().map(|p| p.0));
        Ok(model)
    }
}

impl Session {
    pub fn load_support_fixture_file(&mut self, path: &std::path::Path) -> Result<(), String> {
        let source = crate::scenario::read_regular(path, "support fixture", MAX_BYTES as u64)?;
        self.load_support_fixture(&source)
    }

    /// Replace the session with an isolated test rig. The fixture file,
    /// not the parcel in inspect, is the source for replay.
    pub fn load_support_fixture(&mut self, source: &str) -> Result<(), String> {
        if source.len() > MAX_BYTES {
            return Err(format!("support fixture exceeds {MAX_BYTES} bytes"));
        }
        let blocks = serde_json::from_str(source).map_err(|e| e.to_string())?;
        let rig = PlacedSite {
            plan: Site::new([0.; 2], [16.; 2], None),
            model: Model::rig(blocks)?.into(),
            support: None,
        };
        let mut world = World::default();
        world.sites.insert("rig".into(), rig);
        self.world = world;
        self.clear_wear();
        self.trial = None;
        Ok(())
    }
}

impl World {
    pub(crate) fn support(&self, site: &str, without: Option<&str>) -> Result<Reply<'_>, String> {
        let (site, rig) = self
            .sites
            .get_key_value(site)
            .filter(|(_, s)| !s.model.groups.is_empty())
            .ok_or("site has no authored support groups")?;
        let groups = &rig.model.groups;
        let mut unsupported = Vec::new();
        if let Some(id) = without {
            let mut lost = BTreeSet::new();
            for g in groups {
                if g.id == id {
                    lost.insert(g.id.as_str());
                } else if !g.root && g.parents.iter().all(|p| lost.contains(p.as_str())) {
                    lost.insert(g.id.as_str());
                    unsupported.push(g.id.as_str());
                }
            }
            if !lost.contains(id) {
                return Err("unknown support group".into());
            }
        }
        Ok(Reply::Support {
            site,
            groups,
            unsupported,
        })
    }
}
